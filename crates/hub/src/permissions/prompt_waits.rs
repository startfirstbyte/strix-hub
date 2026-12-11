//! Sổ các lần Claude Code đang chờ người dùng quyết định một thẻ quyền giữa lượt
//! (`hub_permission` → `ask_permission_in_turn`).
//!
//! Thứ tự khóa của cả `permissions`: khóa kết nối DB (`Hub::conn`) trước, sổ này sau. Sổ
//! này chỉ giữ khóa của chính nó trong thời gian ngắn, không bao giờ lấy kết nối DB (hay
//! `await`) khi đang giữ khóa, nên không có vòng chờ nhau.

use std::{collections::HashMap, sync::Mutex, time::Duration};

use tokio::{sync::watch, time::Instant};

use super::PromptOutcome;

/// Nơi `decide_permission` gửi quyết định cho lượt đang chờ một thẻ quyền.
pub(crate) type PromptWaiter = watch::Sender<Option<PromptOutcome>>;

/// Nơi lượt đang chờ nhận quyết định.
pub(crate) type PromptReceiver = watch::Receiver<Option<PromptOutcome>>;

/// Kết quả một lần chờ hết hạn (`PromptWaits::expire`).
pub(crate) enum Expiry {
    /// Không còn mục cho thẻ: `decide_permission` vừa lấy nó (quyết định sắp tới) hoặc lượt
    /// đã bị bỏ (`drop_member`). Trả lại nơi nhận để chờ nốt; nơi gửi bị bỏ thì nó báo lỗi ngay.
    Claimed(PromptReceiver),
    /// Còn lần chờ khác cùng thẻ: thẻ phải mở tiếp cho họ.
    Others,
    /// Đây là lần chờ cuối: mục đã được gỡ, không còn ai chờ thẻ.
    Last,
}

#[derive(Default)]
struct PauseState {
    waiters: usize,
    since: Option<Instant>,
    elapsed: Duration,
}

/// Đồng hồ của một lượt. Nhiều thẻ chờ chồng nhau chỉ tạm dừng đồng hồ một lần.
pub(crate) struct TurnClock<'a> {
    waits: &'a PromptWaits,
    member_id: i64,
    started: Instant,
    pauses: watch::Receiver<PauseState>,
}

impl TurnClock<'_> {
    pub(crate) async fn expire_after(&mut self, timeout: Duration) {
        loop {
            let (paused, remaining) = {
                let state = self.pauses.borrow_and_update();
                let active = state.since
                    .unwrap_or_else(Instant::now)
                    .saturating_duration_since(self.started)
                    .saturating_sub(state.elapsed);
                (state.since.is_some(), timeout.saturating_sub(active))
            };
            if remaining.is_zero() {
                return;
            }
            tokio::select! {
                // Nếu vừa bắt đầu chờ hoặc vừa duyệt, tính lại hạn theo mốc thực tế.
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
    /// id thẻ → (thành viên, nơi gửi quyết định). Nhiều lần gọi `hub_permission` cùng thẻ
    /// (gộp qua `add_requests`) dùng chung một nơi gửi, mỗi lần có một nơi nhận riêng.
    map: Mutex<HashMap<i64, (i64, PromptWaiter)>>,
    clocks: Mutex<HashMap<i64, watch::Sender<PauseState>>>,
}

impl PromptWaits {
    fn map(&self) -> std::sync::MutexGuard<'_, HashMap<i64, (i64, PromptWaiter)>> {
        self.map.lock().expect("prompt_waits")
    }

    /// Đăng ký một lần chờ thẻ `id` của thành viên `member_id`. Gọi khi còn giữ kết nối DB
    /// đã ghi thẻ, để quyết định không lọt vào khoảng giữa lúc thẻ hiện ra và lúc đăng ký.
    pub(crate) fn subscribe(&self, id: i64, member_id: i64) -> PromptReceiver {
        self.map()
            .entry(id)
            .or_insert_with(|| (member_id, watch::channel(None).0))
            .1
            .subscribe()
    }

    /// Thẻ `id` còn lượt đang chờ (chưa bỏ cuộc) không. Chỉ xem, không lấy.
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

    /// Giữ guard trong suốt lần chờ, kể cả khi bên gọi huỷ request.
    pub(crate) fn pause_turn(&self, member_id: i64) -> PermissionPause {
        let clock = self.clocks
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

    /// Lấy nơi gửi của thẻ `id` nếu còn lượt đang chờ nó; mục bị gỡ khỏi sổ. Lấy rồi thì
    /// lần chờ đó không tự đóng thẻ khi hết hạn nữa mà chờ quyết định này (`expire`).
    pub(crate) fn claim(&self, id: i64) -> Option<PromptWaiter> {
        match self.map().remove(&id) {
            Some((_, tx)) if tx.receiver_count() > 0 => Some(tx),
            _ => None,
        }
    }

    /// Một lần chờ hết hạn: gỡ đăng ký của nó (bỏ `rx` ngay trong khóa) rồi báo còn ai khác
    /// chờ thẻ không. Chỉ lần chờ cuối được đóng thẻ.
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

    /// Vòng agent báo lượt của `member_id` đã xong: bỏ mọi lần chờ của nó. Nơi gửi bị bỏ nên
    /// các lần gọi còn treo nhận lỗi và trả "chưa duyệt"; quyết định đến sau đó đi đường
    /// đánh thức agent.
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
