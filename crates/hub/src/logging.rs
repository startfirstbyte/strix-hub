//! Shared diagnostics for the standalone Hub and the desktop process.
use std::{backtrace::Backtrace, panic, path::Path};
use tracing_appender::{
    non_blocking::WorkerGuard,
    rolling::{RollingFileAppender, Rotation},
};
use tracing_subscriber::{EnvFilter, fmt, prelude::*};

const MAX_FILES: usize = 7;

/// Keep the returned guard until shutdown so the writer drains its queue.
#[must_use]
pub fn init_logging(data_dir: &Path, prefix: &str) -> Option<WorkerGuard> {
    let logs = data_dir.join("logs");
    // Retention scans the directory before the appender opens its first file.
    let appender = std::fs::create_dir_all(&logs)
        .map_err(anyhow::Error::from)
        .and_then(|()| {
            RollingFileAppender::builder()
                .rotation(Rotation::DAILY)
                .filename_prefix(prefix)
                .max_log_files(MAX_FILES)
                .build(&logs)
                .map_err(Into::into)
        });
    let (file, guard, failure) = match appender {
        Ok(appender) => {
            let (writer, guard) = tracing_appender::non_blocking(appender);
            // Dependency debug events can include HTTP headers and payloads.
            let layer = fmt::layer()
                .with_ansi(false)
                .with_writer(writer)
                .with_filter(tracing_subscriber::filter::filter_fn(|meta| {
                    matches!(
                        meta.target().split("::").next(),
                        Some("strix" | "strix_app")
                    )
                }));
            (Some(layer), Some(guard), None)
        }
        Err(error) => (None, None, Some(error)),
    };
    tracing_subscriber::registry()
        .with(EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()))
        .with(fmt::layer())
        .with(file)
        .try_init()
        .ok()?;

    let previous = panic::take_hook();
    panic::set_hook(Box::new(move |info| {
        // PanicHookInfo displays both the source location and the string payload.
        tracing::error!(backtrace = %Backtrace::force_capture(), "{info}");
        previous(info);
    }));
    if let Some(error) = failure {
        tracing::warn!(logs = %logs.display(), %error, "File logging unavailable, using stdout only");
    }
    tracing::info!(url = %format_args!("http://127.0.0.1:{}", crate::port()),
        data = %data_dir.display(), logs = %logs.display(), "Starting Strix");
    guard
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{env, fs, process::Command};

    // The subscriber and panic hook are process-wide. Isolate each scenario.
    fn run_child(home: &Path) -> String {
        let output = Command::new(env::current_exe().unwrap())
            .args(["--exact", "logging::tests::logging_child", "--nocapture"])
            .env("STRIX_LOG_TEST_HOME", home)
            .env("RUST_LOG", "debug")
            .env_remove("RUST_BACKTRACE")
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        String::from_utf8(output.stdout).unwrap()
    }

    #[test]
    fn logging_child() {
        let Some(home) = env::var_os("STRIX_LOG_TEST_HOME") else {
            return;
        };
        let home = Path::new(&home);
        let _guard = init_logging(home, "hub.log");
        tracing::debug!("debug marker");
        tracing::debug!(target: "http_client", "private payload");
        assert!(panic::catch_unwind(|| panic!("panic marker")).is_err());
    }

    #[test]
    fn writes_debug_and_panic_details_without_dependency_payloads() {
        let home = tempfile::tempdir().unwrap();
        let stdout = run_child(home.path());
        assert!(stdout.contains("debug marker"));
        let file = fs::read_dir(home.path().join("logs"))
            .unwrap()
            .next()
            .unwrap()
            .unwrap();
        let log = fs::read_to_string(file.path()).unwrap();
        for marker in [
            "Starting Strix",
            "logs=",
            "debug marker",
            "panic marker",
            "logging.rs",
            "backtrace=",
            "logging_child",
        ] {
            assert!(log.contains(marker), "missing {marker} in {log}");
        }
        assert!(!log.contains("private payload"));
        assert!(!log.contains('\x1b'));
    }

    #[test]
    fn retains_seven_hub_files_without_removing_app_logs() {
        let home = tempfile::tempdir().unwrap();
        let logs = home.path().join("logs");
        fs::create_dir(&logs).unwrap();
        let app = logs.join("app.log.2000-01-01");
        fs::write(&app, "").unwrap();
        for day in 1..=9 {
            fs::write(logs.join(format!("hub.log.2000-01-{day:02}")), "").unwrap();
        }
        run_child(home.path());
        assert!(app.exists());
        assert_eq!(fs::read_dir(logs).unwrap().count(), 8);
    }

    #[test]
    fn unavailable_directory_keeps_stdout() {
        let home = tempfile::tempdir().unwrap();
        fs::write(home.path().join("logs"), "").unwrap();
        let stdout = run_child(home.path());
        assert!(stdout.contains("File logging unavailable"));
        assert!(stdout.contains("debug marker"));
    }
}
