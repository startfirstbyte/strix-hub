//! Lifecycle diagnostics for provider turns. Output is measured by arrival time only.

use std::{
    io,
    pin::Pin,
    process::ExitStatus,
    sync::{Arc, Mutex, OnceLock},
    task::{Context, Poll},
    time::Duration,
};

use tokio::{
    io::{AsyncRead, ReadBuf},
    process::Child,
    time::{Instant, sleep},
};

const STALL_PERIOD: Duration = Duration::from_secs(5 * 60);
const STALL_PERIOD_ENV: &str = "STRIX_TURN_STALL_SECS";

fn stall_period() -> Duration {
    static PERIOD: OnceLock<Duration> = OnceLock::new();
    *PERIOD.get_or_init(|| stall_period_from(std::env::var(STALL_PERIOD_ENV).ok().as_deref()))
}

fn stall_period_from(value: Option<&str>) -> Duration {
    value
        .and_then(|value| value.trim().parse::<u64>().ok())
        .filter(|seconds| *seconds > 0)
        .map(Duration::from_secs)
        .filter(|period| Instant::now().checked_add(*period).is_some())
        .unwrap_or(STALL_PERIOD)
}

#[derive(Default)]
pub(super) struct TurnReport {
    pub(super) process: Option<ProviderProcess>,
    interruption: Option<&'static str>,
}

impl TurnReport {
    pub(super) fn spawned(&mut self, child: &Child) -> &mut ProviderProcess {
        self.process.insert(ProviderProcess::new(child.id()))
    }

    pub(super) fn cancelled(&mut self) {
        self.interruption = Some("cancelled");
    }

    pub(super) fn timed_out(&mut self) {
        self.interruption = Some("timeout");
    }

    pub(super) fn outcome(&self, succeeded: bool) -> &'static str {
        self.interruption
            .unwrap_or(if succeeded { "success" } else { "error" })
    }
}

pub(super) struct ProviderProcess {
    pub(super) pid: Option<u32>,
    pub(super) status: Option<ExitStatus>,
    pub(super) output: OutputActivity,
}

impl ProviderProcess {
    fn new(pid: Option<u32>) -> Self {
        tracing::info!(pid, "Provider process spawned");
        Self {
            pid,
            status: None,
            output: OutputActivity::new(),
        }
    }

    pub(super) fn exited(&mut self, status: ExitStatus) {
        self.status = Some(status);
        self.output.stop();
        tracing::info!(pid = self.pid, exit_code = status.code(), status = %status,
            "Provider process exited");
    }
}

#[derive(Clone)]
pub(super) struct OutputActivity(Arc<Mutex<Option<Instant>>>);

impl OutputActivity {
    fn new() -> Self {
        Self(Arc::new(Mutex::new(Some(Instant::now()))))
    }

    pub(super) fn observe<R>(&self, reader: R) -> ObservedOutput<R> {
        ObservedOutput::new(reader, Some(self))
    }

    fn stop(&self) {
        *crate::lock_or_recover(&self.0, "provider_output_activity") = None;
    }

    pub(super) async fn warn_if_silent(&self, pid: Option<u32>) {
        self.warn_after(pid, stall_period()).await;
    }

    async fn warn_after(&self, pid: Option<u32>, period: Duration) {
        loop {
            let remaining = {
                let mut last = crate::lock_or_recover(&self.0, "provider_output_activity");
                let Some(last_output) = *last else { return };
                let idle = last_output.elapsed();
                if idle >= period {
                    *last = None;
                    drop(last);
                    tracing::warn!(
                        pid,
                        idle_secs = idle.as_secs(),
                        "Provider turn has no output"
                    );
                    return;
                }
                period - idle
            };
            sleep(remaining).await;
        }
    }
}

pub(super) struct ObservedOutput<R> {
    reader: R,
    activity: Option<OutputActivity>,
}

impl<R> ObservedOutput<R> {
    pub(super) fn new(reader: R, activity: Option<&OutputActivity>) -> Self {
        Self {
            reader,
            activity: activity.cloned(),
        }
    }
}

impl<R: AsyncRead + Unpin> AsyncRead for ObservedOutput<R> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let start = buf.filled().len();
        let polled = Pin::new(&mut self.reader).poll_read(cx, buf);
        if matches!(polled, Poll::Ready(Ok(()))) && buf.filled().len() > start {
            let monitoring = self.activity.as_ref().is_some_and(|activity| {
                let mut last = crate::lock_or_recover(&activity.0, "provider_output_activity");
                if let Some(last) = last.as_mut() {
                    *last = Instant::now();
                    true
                } else {
                    false
                }
            });
            if !monitoring {
                self.activity = None;
            }
        }
        polled
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    #[test]
    fn stall_period_accepts_positive_seconds() {
        assert_eq!(stall_period_from(Some(" 15 ")), Duration::from_secs(15));
        for invalid in [None, Some("0"), Some("-1"), Some("invalid")] {
            assert_eq!(stall_period_from(invalid), STALL_PERIOD);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn partial_output_resets_idle_time_and_only_one_warning_is_logged() {
        use tracing::instrument::WithSubscriber;

        let capture = tempfile::NamedTempFile::new().unwrap();
        let subscriber = tracing_subscriber::fmt()
            .with_ansi(false)
            .with_writer(capture.reopen().unwrap())
            .finish();
        let activity = OutputActivity::new();
        let monitor = activity.clone();
        let warning = tokio::spawn(
            async move {
                monitor.warn_after(Some(42), Duration::from_secs(5)).await;
                monitor.warn_after(Some(42), Duration::from_secs(5)).await;
            }
            .with_subscriber(subscriber),
        );
        let (reader, mut writer) = tokio::io::duplex(16);
        let mut reader = activity.observe(reader);

        tokio::time::advance(Duration::from_secs(4)).await;
        writer.write_all(b"canary").await.unwrap();
        reader.read_exact(&mut [0; 6]).await.unwrap();
        tokio::time::advance(Duration::from_secs(4)).await;
        tokio::task::yield_now().await;
        assert!(!warning.is_finished());
        assert!(std::fs::read_to_string(capture.path()).unwrap().is_empty());

        tokio::time::advance(Duration::from_secs(2)).await;
        warning.await.unwrap();
        let log = std::fs::read_to_string(capture.path()).unwrap();
        assert_eq!(log.matches("Provider turn has no output").count(), 1);
        assert!(log.contains("WARN") && log.contains("pid=42") && log.contains("idle_secs="));
        assert!(!log.contains("canary"));
    }
}
