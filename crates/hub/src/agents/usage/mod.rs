//! Account usage limits, read from each provider's own CLI without starting a model turn.

mod antigravity;
mod claude;
mod codex;

pub(crate) use claude::reset_time as claude_reset_time;

use std::{
    path::{Path, PathBuf},
    sync::LazyLock,
    time::{Duration, Instant},
};

use anyhow::{Context, Result};
use serde::Serialize;
use tokio::sync::Mutex;

use super::{Provider, auth_status, find_cli};

const LOG_TARGET: &str = module_path!();
const CACHE_TTL: Duration = Duration::from_secs(10 * 60);
const PROBE_TIMEOUT: Duration = Duration::from_secs(45);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum UsageStatus {
    Ok,
    /// The last refresh failed; the limits are from `checked_at`.
    Stale,
    NotInstalled,
    SignedOut,
    Unavailable,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct UsageWindow {
    pub(crate) window_minutes: u32,
    pub(crate) used_percent: u8,
    /// Unix seconds.
    pub(crate) resets_at: Option<i64>,
}

/// Windows that share one quota, such as a model family.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub(crate) struct UsageGroup {
    pub(crate) name: Option<String>,
    pub(crate) note: Option<String>,
    pub(crate) windows: Vec<UsageWindow>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Limits {
    pub(crate) plan: Option<String>,
    pub(crate) groups: Vec<UsageGroup>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct ProviderUsage {
    pub(crate) provider: Provider,
    pub(crate) status: UsageStatus,
    pub(crate) plan: Option<String>,
    pub(crate) groups: Vec<UsageGroup>,
    /// Unix seconds at which `groups` was read.
    pub(crate) checked_at: i64,
    pub(crate) message: Option<String>,
}

impl ProviderUsage {
    fn without_limits(provider: Provider, status: UsageStatus, message: &str) -> Self {
        Self {
            provider,
            status,
            plan: None,
            groups: Vec::new(),
            checked_at: chrono::Utc::now().timestamp(),
            message: Some(message.to_owned()),
        }
    }

    fn signed_out(provider: Provider) -> Self {
        Self::without_limits(
            provider,
            UsageStatus::SignedOut,
            "Sign in required. Open Connections to sign in.",
        )
    }

    fn from_limits(provider: Provider, limits: Limits) -> Self {
        Self {
            provider,
            status: UsageStatus::Ok,
            plan: limits.plan,
            groups: limits.groups,
            checked_at: chrono::Utc::now().timestamp(),
            message: None,
        }
    }
}

#[derive(Default)]
struct Slot {
    cached: Option<(Instant, ProviderUsage)>,
}

impl Slot {
    /// Failures are cached too, so opening a room does not restart a failing CLI every time.
    async fn read<F>(&mut self, refresh: bool, probe: F) -> ProviderUsage
    where
        F: Future<Output = ProviderUsage>,
    {
        if !refresh
            && let Some((at, usage)) = &self.cached
            && at.elapsed() < CACHE_TTL
        {
            return usage.clone();
        }
        let mut usage = probe.await;
        if usage.status == UsageStatus::Unavailable
            && let Some((_, last)) = &self.cached
            && !last.groups.is_empty()
        {
            usage = ProviderUsage {
                status: UsageStatus::Stale,
                message: Some("Could not refresh. Showing the last recorded limits.".to_owned()),
                ..last.clone()
            };
        }
        self.cached = Some((Instant::now(), usage.clone()));
        usage
    }
}

static SLOTS: LazyLock<[Mutex<Slot>; 3]> = LazyLock::new(Default::default);

pub(crate) async fn read(provider: Provider, refresh: bool) -> ProviderUsage {
    let index = match provider {
        Provider::Claude => 0,
        Provider::Antigravity => 1,
        Provider::Codex => 2,
    };
    SLOTS[index]
        .lock()
        .await
        .read(refresh, probe(provider))
        .await
}

async fn probe(provider: Provider) -> ProviderUsage {
    let Some(program) = find_cli(provider) else {
        return ProviderUsage::without_limits(
            provider,
            UsageStatus::NotInstalled,
            "Not installed.",
        );
    };
    if auth_status(provider, &program)
        .await
        .is_some_and(|auth| !auth.logged_in)
    {
        return ProviderUsage::signed_out(provider);
    }
    let limits = tokio::time::timeout(PROBE_TIMEOUT, limits(provider, &program))
        .await
        .context("The CLI took too long to answer")
        .and_then(|result| result);
    match limits {
        Ok(limits) => ProviderUsage::from_limits(provider, limits),
        Err(error) if antigravity::is_signed_out(&error) => ProviderUsage::signed_out(provider),
        Err(error) => {
            tracing::warn!(target: LOG_TARGET, ?provider, %error, "Could not read provider usage");
            ProviderUsage::without_limits(
                provider,
                UsageStatus::Unavailable,
                "Usage is not available from this CLI right now.",
            )
        }
    }
}

async fn limits(provider: Provider, program: &Path) -> Result<Limits> {
    match provider {
        Provider::Claude => claude::limits(program).await,
        Provider::Antigravity => antigravity::limits(program).await,
        Provider::Codex => codex::limits(program).await,
    }
}

/// A neutral folder, so a usage check loads no project settings.
fn probe_folder() -> PathBuf {
    std::env::temp_dir()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ok() -> ProviderUsage {
        ProviderUsage::from_limits(
            Provider::Codex,
            Limits {
                plan: None,
                groups: vec![UsageGroup::default()],
            },
        )
    }

    fn failed() -> ProviderUsage {
        ProviderUsage::without_limits(Provider::Codex, UsageStatus::Unavailable, "no")
    }

    #[tokio::test]
    async fn caches_until_refresh_and_keeps_limits_when_refresh_fails() {
        let mut slot = Slot::default();
        assert_eq!(
            slot.read(false, async { ok() }).await.status,
            UsageStatus::Ok
        );
        assert_eq!(
            slot.read(false, async { failed() }).await.status,
            UsageStatus::Ok
        );

        let stale = slot.read(true, async { failed() }).await;
        assert_eq!(stale.status, UsageStatus::Stale);
        assert_eq!(stale.groups.len(), 1);
        assert_eq!(
            slot.read(true, async { failed() }).await.status,
            UsageStatus::Stale
        );
    }

    #[tokio::test]
    async fn reports_a_first_failure_as_unavailable() {
        let mut slot = Slot::default();
        let usage = slot.read(false, async { failed() }).await;
        assert_eq!(usage.status, UsageStatus::Unavailable);
    }
}
