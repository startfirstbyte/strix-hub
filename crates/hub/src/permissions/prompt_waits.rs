//! Registry of Claude Code turns awaiting a decision on a permission request
//! (`hub_permission` → `ask_permission_in_turn`).
//!
//! Across `permissions`, acquire the database connection lock (`Hub::conn`) before this registry's lock.
//! Release the registry lock before opening a database connection
//! or awaiting an operation to avoid deadlocks.

use std::{collections::HashMap, sync::Mutex, time::Duration};

use tokio::{sync::watch, time::Instant};

use super::PromptOutcome;

/// Where `decide_permission` sends the decision to the turn is waiting for a license card.
pub(crate) type PromptWaiter = watch::Sender<Option<PromptOutcome>>;

/// It's time to make a decision.
pub(crate) type PromptReceiver = watch::Receiver<Option<PromptOutcome>>;

/// The result is a one-time expiration (`PromptWaits::expire`).
pub(crate) enum Expiry {
    /// No more items for the card: `decide_permission` just picked it up (coming decision) or turn
    /// is abandoned (`drop_member`). Returns to the receiver to wait for the note; the sender is abandoned and it reports the error immediately.
    Claimed(PromptReceiver),
    /// And the other wait is the same card: the card has to be reopened for them.
    Others,
    /// This is the last time: the item has been removed, no one is waiting for the card.
    Last,
}

#[derive(Default)]
struct PauseState {
    waiters: usize,
    since: Option<Instant>,
    elapsed: Duration,
}

/// Multiple cards stacked together only pauses the clock once.
pub(crate) struct TurnClock<'a> {
    waits: &'a PromptWaits,
    member_id: i64,
    started: Instant,
    pauses: watch::Receiver<PauseState>,
}

impl TurnClock<'_> {
    pub(crate) fn wait_for_approval(&self) -> impl Future<Output = ()> + use<> {
        let mut pauses = self.pauses.clone();
        async move {
            let _ = pauses.wait_for(|state| state.waiters > 0).await;
        }
    }

    pub(crate) async fn expire_after(&mut self, timeout: Duration) {
        loop {
            let (paused, remaining) = {
                let state = self.pauses.borrow_and_update();
                let active = state
                    .since
                    .unwrap_or_else(Instant::now)
                    .saturating_duration_since(self.started)
                    .saturating_sub(state.elapsed);
                (state.since.is_some(), timeout.saturating_sub(active))
            };
            if remaining.is_zero() {
                return;
            }
            tokio::select! {
                // If you're just starting to wait or just approve, re-count the limit according to the actual score.
                biased;
                change = self.pauses.changed() => {
                    if change.is_err() {
                        tokio::time::sleep(remaining).await;
                        return;
                    }
                }
                _ = tokio::time::sleep(remaining), if !paused => {}
            }
        }
    }
}

impl Drop for TurnClock<'_> {
    fn drop(&mut self) {
        self.waits
            .clocks
            .lock()
            .expect("turn clocks")
            .remove(&self.member_id);
    }
}

pub(crate) struct PermissionPause(Option<watch::Sender<PauseState>>);

impl Drop for PermissionPause {
    fn drop(&mut self) {
        if let Some(clock) = &self.0 {
            clock.send_modify(|state| {
                state.waiters -= 1;
                if state.waiters == 0
                    && let Some(start) = state.since.take()
                {
                    state.elapsed += start.elapsed();
                }
            });
        }
    }
}

#[derive(Default)]
pub(crate) struct PromptWaits {
    /// ID card → (members, where the decision is made). `hub_permission` The same card.
    /// (via `add_requests`) sharing a sending point, each with its own receiving point.
    map: Mutex<HashMap<i64, (i64, PromptWaiter)>>,
    clocks: Mutex<HashMap<i64, watch::Sender<PauseState>>>,
}

impl PromptWaits {
    fn map(&self) -> std::sync::MutexGuard<'_, HashMap<i64, (i64, PromptWaiter)>> {
        self.map.lock().expect("prompt_waits")
    }

    /// Register once for the `id` card of the `member_id` member. Call while still holding the DB connection
    /// They've written the card, so they decide not to go back and forth between when the card came out and when they signed up.
    pub(crate) fn subscribe(&self, id: i64, member_id: i64) -> PromptReceiver {
        self.map()
            .entry(id)
            .or_insert_with(|| (member_id, watch::channel(None).0))
            .1
            .subscribe()
    }

    /// The `id` card is still waiting.
    pub(crate) fn has_live_waiter(&self, id: i64) -> bool {
        self.map()
            .get(&id)
            .is_some_and(|(_, tx)| tx.receiver_count() > 0)
    }

    pub(crate) fn track_turn(&self, member_id: i64) -> TurnClock<'_> {
        let (clock, pauses) = watch::channel(PauseState::default());
        let started = Instant::now();
        self.clocks
            .lock()
            .expect("turn clocks")
            .insert(member_id, clock);
        TurnClock {
            waits: self,
            member_id,
            started,
            pauses,
        }
    }

    /// Keep a guard throughout the wait, even when the call is cancelled.
    pub(crate) fn pause_turn(&self, member_id: i64) -> PermissionPause {
        let clock = self
            .clocks
            .lock()
            .expect("turn clocks")
            .get(&member_id)
            .cloned();
        if let Some(clock) = &clock {
            clock.send_modify(|state| {
                if state.waiters == 0 {
                    state.since = Some(Instant::now());
                }
                state.waiters += 1;
            });
        }
        PermissionPause(clock)
    }

    /// Take the `id` card if it's still waiting for it; the item is removed from the ledger.
    /// That wait is not self-closing when it expires but waiting for this decision (`expire`).
    pub(crate) fn claim(&self, id: i64) -> Option<PromptWaiter> {
        match self.map().remove(&id) {
            Some((_, tx)) if tx.receiver_count() > 0 => Some(tx),
            _ => None,
        }
    }

    /// Once it expires: unregister it (leaving `rx` in lock) and call someone else.
    /// Only the last time you wait, the card is closed.
    pub(crate) fn expire(&self, id: i64, rx: PromptReceiver) -> Expiry {
        let mut map = self.map();
        let Some((_, tx)) = map.get(&id) else {
            return Expiry::Claimed(rx);
        };
        drop(rx);
        if tx.receiver_count() == 0 {
            map.remove(&id);
            Expiry::Last
        } else {
            Expiry::Others
        }
    }

    /// `member_id`'s round of agents is over: drop all its waiting.
    /// The calls are still suspended and "not approved" are returned; the decision is then taken to leave.
    /// Wake up the agent.
    pub(crate) fn drop_member(&self, member_id: i64) {
        self.map().retain(|_, (m, _)| *m != member_id);
    }

    #[cfg(test)]
    pub(crate) fn receivers(&self, id: i64) -> usize {
        self.map().get(&id).map_or(0, |(_, tx)| tx.receiver_count())
    }

    #[cfg(test)]
    pub(crate) fn is_empty(&self) -> bool {
        self.map().is_empty()
    }
}
