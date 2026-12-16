//! Synchronization helpers for the Hub.
//!
//! Policy for `std::sync::Mutex` poisoning: recover the inner guard via
//! `PoisonError::into_inner`, clear the poison flag so the warning is emitted
//! once per panic, and log only the static lock name. A panic inside one agent
//! turn or request must not cascade and bring down the whole Hub.

use std::sync::{Mutex, MutexGuard};

const LOG_TARGET: &str = module_path!();

/// Acquire a `std::sync::Mutex`, recovering its guard if a prior panic poisoned it.
#[expect(
    clippy::disallowed_methods,
    reason = "this is the helper that other code must use"
)]
pub(crate) fn lock_or_recover<'a, T>(mutex: &'a Mutex<T>, name: &'static str) -> MutexGuard<'a, T> {
    match mutex.lock() {
        Ok(guard) => guard,
        Err(poisoned) => {
            tracing::warn!(
                target: LOG_TARGET,
                lock = name,
                "Recovered poisoned mutex after a panic"
            );
            mutex.clear_poison();
            poisoned.into_inner()
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use super::lock_or_recover;

    fn keep_warn_callsites_enabled() {
        static INSTALLED: std::sync::Once = std::sync::Once::new();
        INSTALLED.call_once(|| {
            let _ = tracing::subscriber::set_global_default(
                tracing_subscriber::fmt()
                    .with_max_level(tracing::Level::WARN)
                    .with_writer(std::io::sink)
                    .finish(),
            );
        });
    }

    #[test]
    fn poisoned_mutex_recovers_data_and_logs_static_lock_name_once() {
        keep_warn_callsites_enabled();

        let shared = Arc::new(Mutex::new(vec![1_i64, 2]));
        let poisoner = Arc::clone(&shared);
        let handle = std::thread::spawn(move || {
            let mut guard = poisoner.lock().unwrap();
            guard.push(3);
            panic!("secret_panic_payload_must_not_be_logged");
        });
        assert!(handle.join().is_err());
        assert!(shared.is_poisoned());

        let capture = tempfile::NamedTempFile::new().unwrap();
        let subscriber = tracing_subscriber::fmt()
            .with_ansi(false)
            .with_max_level(tracing::Level::WARN)
            .with_writer(capture.reopen().unwrap())
            .finish();

        tracing::subscriber::with_default(subscriber, || {
            {
                let mut guard = lock_or_recover(&shared, "demo_lock");
                assert_eq!(*guard, [1, 2, 3]);
                guard.push(4);
            }
            // A subsequent lock after clear_poison succeeds without logging again.
            let guard = lock_or_recover(&shared, "demo_lock");
            assert_eq!(*guard, [1, 2, 3, 4]);
        });

        assert!(!shared.is_poisoned());
        let log = std::fs::read_to_string(capture.path()).unwrap();
        let warn_lines: Vec<&str> = log
            .lines()
            .filter(|line| line.contains("Recovered poisoned mutex after a panic"))
            .collect();
        assert_eq!(warn_lines.len(), 1, "expected one warning, got: {log:?}");
        assert!(
            warn_lines[0].contains("lock=\"demo_lock\""),
            "expected static lock name in log: {log:?}"
        );
        assert!(
            !log.contains("secret_panic_payload_must_not_be_logged"),
            "panic payload must not be logged: {log:?}"
        );
    }
}
