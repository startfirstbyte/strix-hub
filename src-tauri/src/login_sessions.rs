use std::{
    collections::{HashMap, hash_map::Entry},
    sync::{Arc, Mutex, MutexGuard},
};

struct LoginAttempt<T> {
    token: Arc<()>,
    session: Option<T>,
}

pub(super) struct LoginSessions<T> {
    attempts: Mutex<HashMap<&'static str, LoginAttempt<T>>>,
}

impl<T> LoginSessions<T> {
    pub(super) fn new() -> Self {
        Self {
            attempts: Mutex::new(HashMap::new()),
        }
    }

    #[expect(
        clippy::disallowed_methods,
        reason = "`lock_or_recover` is private to strix-hub, and this recovers the same way"
    )]
    fn lock(&self) -> MutexGuard<'_, HashMap<&'static str, LoginAttempt<T>>> {
        match self.attempts.lock() {
            Ok(guard) => guard,
            Err(poisoned) => {
                tracing::warn!(
                    lock = "login_sessions",
                    "Recovered poisoned mutex after a panic"
                );
                self.attempts.clear_poison();
                poisoned.into_inner()
            }
        }
    }

    pub(super) fn begin(&self, provider: &'static str, token: Arc<()>) -> Option<T> {
        let previous = self.lock().insert(
            provider,
            LoginAttempt {
                token,
                session: None,
            },
        );
        previous.and_then(|attempt| attempt.session)
    }

    pub(super) fn install(
        &self,
        provider: &'static str,
        token: &Arc<()>,
        session: T,
    ) -> Result<(), T> {
        let mut attempts = self.lock();
        match attempts.get_mut(provider) {
            Some(attempt) if Arc::ptr_eq(&attempt.token, token) && attempt.session.is_none() => {
                attempt.session = Some(session);
                Ok(())
            }
            _ => Err(session),
        }
    }

    pub(super) fn finish(&self, provider: &'static str, token: &Arc<()>) -> Option<T> {
        match self.lock().entry(provider) {
            Entry::Occupied(entry) if Arc::ptr_eq(&entry.get().token, token) => {
                entry.remove().session
            }
            _ => None,
        }
    }

    pub(super) fn cancel(&self, provider: &'static str) -> Option<T> {
        let removed = self.lock().remove(provider);
        removed.and_then(|attempt| attempt.session)
    }

    pub(super) fn drain(&self) -> impl Iterator<Item = T> {
        let attempts = std::mem::take(&mut *self.lock());
        attempts.into_values().filter_map(|attempt| attempt.session)
    }
}

impl<T: Clone> LoginSessions<T> {
    pub(super) fn active(&self, provider: &'static str) -> Option<T> {
        self.lock().get(provider)?.session.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn canceled_start_cannot_install_its_session() {
        let sessions = LoginSessions::new();
        let attempt = Arc::new(());
        sessions.begin("claude", Arc::clone(&attempt));

        assert_eq!(sessions.cancel("claude"), None);
        assert_eq!(sessions.install("claude", &attempt, "late"), Err("late"));
        assert_eq!(sessions.active("claude"), None);
    }

    #[test]
    fn stale_start_and_completion_leave_the_replacement_active() {
        let sessions = LoginSessions::new();
        let old = Arc::new(());
        let current = Arc::new(());
        sessions.begin("claude", Arc::clone(&old));
        sessions.begin("claude", Arc::clone(&current));

        assert_eq!(sessions.install("claude", &current, "current"), Ok(()));
        assert_eq!(sessions.install("claude", &old, "old"), Err("old"));
        assert_eq!(sessions.finish("claude", &old), None);
        assert_eq!(sessions.active("claude"), Some("current"));
        assert_eq!(sessions.cancel("claude"), Some("current"));
    }

    #[test]
    fn completion_during_start_prevents_late_install() {
        let sessions = LoginSessions::new();
        let attempt = Arc::new(());
        sessions.begin("claude", Arc::clone(&attempt));

        assert_eq!(sessions.finish("claude", &attempt), None);
        assert_eq!(sessions.install("claude", &attempt, "done"), Err("done"));
        assert_eq!(sessions.active("claude"), None);
    }

    #[test]
    fn shutdown_drains_running_sessions_and_invalidates_pending_starts() {
        let sessions = LoginSessions::new();
        let running = Arc::new(());
        let pending = Arc::new(());
        sessions.begin("claude", Arc::clone(&running));
        sessions.begin("codex", Arc::clone(&pending));
        assert_eq!(sessions.install("claude", &running, "running"), Ok(()));

        assert_eq!(sessions.drain().collect::<Vec<_>>(), ["running"]);
        assert_eq!(sessions.active("claude"), None);
        assert_eq!(sessions.install("codex", &pending, "late"), Err("late"));
    }
}
