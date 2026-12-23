use std::{
    path::PathBuf,
    sync::{
        Arc, LazyLock, Mutex,
        atomic::{AtomicU64, Ordering},
    },
};

use axum::{
    Json,
    extract::{Path, Query, State},
};
use serde::Deserialize;
use serde_json::json;

use super::ApiResult;
use crate::{agents::Provider, hub::Hub};

#[derive(Deserialize)]
pub(super) struct SendNow {
    message_id: i64,
}

/// Answer a queued message now, in a read-only run beside the member's turns.
pub(super) async fn send_now(
    State(h): State<Arc<Hub>>,
    Path(id): Path<i64>,
    Json(body): Json<SendNow>,
) -> ApiResult {
    let hub = h.clone();
    h.run_blocking(move |_| hub.queue_answer_run(id, body.message_id))
        .await?;
    Ok(Json(json!({"ok": true})))
}

/// Reopening the old version of Agent Strix is open.
pub(super) async fn resume_agent(State(h): State<Arc<Hub>>, Path(id): Path<i64>) -> ApiResult {
    h.run_blocking(move |h| h.resume_agent(id)).await?;
    Ok(Json(json!({"ok": true})))
}

pub(super) async fn restart_agent(State(h): State<Arc<Hub>>, Path(id): Path<i64>) -> ApiResult {
    h.run_blocking(move |h| h.restart_agent(id)).await?;
    Ok(Json(json!({"ok": true})))
}

#[derive(Deserialize)]
pub(super) struct LaunchAgent {
    provider: String,
    #[serde(default)]
    label_ids: Vec<i64>,
    model: Option<String>,
    effort: Option<String>,
}

pub(super) async fn launch_agent(
    State(h): State<Arc<Hub>>,
    Path(code): Path<String>,
    Json(a): Json<LaunchAgent>,
) -> ApiResult {
    let p = crate::agents::Provider::parse(&a.provider)?;
    let id = h
        .run_blocking(move |h| {
            h.launch_labels_agent(
                &code,
                p,
                &a.label_ids,
                a.model.as_deref(),
                a.effort.as_deref(),
            )
        })
        .await?;
    Ok(Json(json!({"id": id})))
}

/// The `/providers` result is kept as follows: Open Connections or add an agent that doesn't run again
/// `claude --version`, `agy --version`, `agy models` Every time. Every time. `agy` You can do it.
/// It opens the background update process itself, and that process creates a pop-up window on Windows.
const PROVIDERS_TTL: std::time::Duration = std::time::Duration::from_secs(10 * 60);

struct CachedEntry {
    at: std::time::Instant,
    path: String,
    info: crate::agents::CliInfo,
}

struct InFlightEntry {
    id: u64,
    path: Option<String>,
    /// This flight is due to `Supersede`'s request to open.
    supersede: bool,
    rx: tokio::sync::watch::Receiver<Option<crate::agents::CliInfo>>,
}

#[derive(Default)]
struct ProviderSlot {
    cached: Option<CachedEntry>,
    in_flight: Option<InFlightEntry>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ProviderRefresh {
    Cached,
    Refresh,
    /// The new probe, not waiting for the probe to run: the probe may have read the status before posting.
    /// The results of the old probe didn't override the cache. `Supersede` close together.
    /// We'll use a probe together.
    Supersede,
}

/// Clear `in_flight` if the survey task is cancelled or panics before completion,
/// Avoid making any further requests stuck or waiting for the wrong channel to close.
struct InFlightGuard {
    slot: Arc<Mutex<ProviderSlot>>,
    id: u64,
    tx: tokio::sync::watch::Sender<Option<crate::agents::CliInfo>>,
    completed: bool,
}

impl Drop for InFlightGuard {
    fn drop(&mut self) {
        if !self.completed {
            let mut slot = crate::lock_or_recover(&self.slot, "provider_cache");
            if slot.in_flight.as_ref().is_some_and(|f| f.id == self.id) {
                slot.in_flight = None;
            }
        }
    }
}

pub(crate) struct ProviderCache {
    slots: [Arc<Mutex<ProviderSlot>>; 3],
    next_flight_id: AtomicU64,
    find_cli: Box<dyn Fn(Provider) -> Option<PathBuf> + Send + Sync>,
}

impl Default for ProviderCache {
    fn default() -> Self {
        Self::new()
    }
}

pub(super) static PROVIDERS_CACHE: LazyLock<Arc<ProviderCache>> =
    LazyLock::new(|| Arc::new(ProviderCache::new()));

async fn wait_in_flight(
    rx: &mut tokio::sync::watch::Receiver<Option<crate::agents::CliInfo>>,
) -> Option<crate::agents::CliInfo> {
    loop {
        if let Some(info) = rx.borrow_and_update().clone() {
            return Some(info);
        }
        if rx.changed().await.is_err() {
            return rx.borrow().clone();
        }
    }
}

/// Whether a request waits for a running probe or starts one.
enum ProbeRole {
    Wait(tokio::sync::watch::Receiver<Option<crate::agents::CliInfo>>),
    Lead {
        flight_id: u64,
        tx: tokio::sync::watch::Sender<Option<crate::agents::CliInfo>>,
    },
}

fn cached_info(
    slot: &Mutex<ProviderSlot>,
    path: &str,
    ttl: std::time::Duration,
) -> Option<crate::agents::CliInfo> {
    let guard = crate::lock_or_recover(slot, "provider_cache");
    guard
        .cached
        .as_ref()
        .filter(|c| c.path == path && c.at.elapsed() < ttl)
        .map(|c| c.info.clone())
}

/// Update the cache with a finished probe and end its flight. A probe that a newer flight
/// replaced changes neither.
fn store_probe(
    slot: &Mutex<ProviderSlot>,
    flight_id: u64,
    refresh: ProviderRefresh,
    expected_path: Option<&str>,
    probe_res: &crate::agents::CliProbe,
) -> crate::agents::CliInfo {
    use crate::agents::CliProbe;

    let mut guard = crate::lock_or_recover(slot, "provider_cache");
    let is_current = guard.in_flight.as_ref().is_some_and(|f| f.id == flight_id);
    let info = match probe_res {
        CliProbe::Ready(info) => {
            if is_current
                && let Some(ref probed_path) = info.path
                && expected_path == Some(probed_path.as_str())
            {
                guard.cached = Some(CachedEntry {
                    at: std::time::Instant::now(),
                    path: probed_path.clone(),
                    info: info.clone(),
                });
            }
            info.clone()
        }
        CliProbe::NotFound(info) | CliProbe::Failed(info) => {
            if is_current
                && (refresh != ProviderRefresh::Cached
                    || expected_path.is_none()
                    || guard
                        .cached
                        .as_ref()
                        .is_some_and(|c| Some(c.path.as_str()) == expected_path))
            {
                guard.cached = None;
            }
            info.clone()
        }
    };
    if is_current {
        guard.in_flight = None;
    }
    info
}

impl ProviderCache {
    pub(crate) fn new() -> Self {
        Self::with_cli_resolver(crate::agents::find_cli)
    }

    pub(super) fn with_cli_resolver(
        find_cli: impl Fn(Provider) -> Option<PathBuf> + Send + Sync + 'static,
    ) -> Self {
        Self {
            slots: [
                Arc::new(Mutex::new(ProviderSlot::default())),
                Arc::new(Mutex::new(ProviderSlot::default())),
                Arc::new(Mutex::new(ProviderSlot::default())),
            ],
            next_flight_id: AtomicU64::new(1),
            find_cli: Box::new(find_cli),
        }
    }

    fn slot(&self, p: crate::agents::Provider) -> &Arc<Mutex<ProviderSlot>> {
        match p {
            crate::agents::Provider::Codex => &self.slots[2],
            crate::agents::Provider::Claude => &self.slots[0],
            crate::agents::Provider::Antigravity => &self.slots[1],
        }
    }

    fn join_or_lead(
        &self,
        slot: &Mutex<ProviderSlot>,
        path: &Option<String>,
        refresh: ProviderRefresh,
    ) -> ProbeRole {
        let mut guard = crate::lock_or_recover(slot, "provider_cache");
        // Supersede only waits for another Supersede flight with the same path (the two requests to
        // approach each other after logging in); the flight usually may have read the old state.
        let joinable = guard
            .in_flight
            .as_ref()
            .filter(|f| f.path == *path && (refresh != ProviderRefresh::Supersede || f.supersede));
        if let Some(existing) = joinable {
            ProbeRole::Wait(existing.rx.clone())
        } else {
            if refresh == ProviderRefresh::Supersede {
                guard.cached = None;
            }
            let (tx, rx) = tokio::sync::watch::channel(None);
            let flight_id = self.next_flight_id.fetch_add(1, Ordering::Relaxed);
            guard.in_flight = Some(InFlightEntry {
                id: flight_id,
                path: path.clone(),
                supersede: refresh == ProviderRefresh::Supersede,
                rx,
            });
            ProbeRole::Lead { flight_id, tx }
        }
    }

    pub(super) async fn provider_info(
        &self,
        p: crate::agents::Provider,
        refresh: ProviderRefresh,
    ) -> crate::agents::CliInfo {
        self.provider_info_with(
            p,
            refresh,
            PROVIDERS_TTL,
            |provider| (self.find_cli)(provider).map(|path| path.display().to_string()),
            |provider, path| async move {
                crate::agents::probe_cli_at(provider, path.map(std::path::PathBuf::from)).await
            },
            |path| async move { crate::agents::auth_status(p, &path).await },
        )
        .await
    }

    pub(super) async fn provider_info_with<F, P, PFut, A, AFut>(
        &self,
        p: crate::agents::Provider,
        refresh: ProviderRefresh,
        ttl: std::time::Duration,
        mut find_path: F,
        mut probe: P,
        mut check_auth: A,
    ) -> crate::agents::CliInfo
    where
        F: FnMut(crate::agents::Provider) -> Option<String>,
        P: FnMut(crate::agents::Provider, Option<String>) -> PFut,
        PFut: std::future::Future<Output = crate::agents::CliProbe> + Send + 'static,
        A: FnMut(std::path::PathBuf) -> AFut,
        AFut: std::future::Future<Output = Option<crate::agents::AuthStatus>>,
    {
        let slot = self.slot(p);
        loop {
            let path = find_path(p);

            // 1. When not pressing refresh and finding CLI, cache checking with `path` is limited.
            if refresh == ProviderRefresh::Cached
                && let Some(ref current_path) = path
            {
                let hit = cached_info(slot, current_path, ttl);
                if let Some(mut info) = hit {
                    // Cache-free login status: users can both log in/log out of the app.
                    // Read-only with the light-readable provider, do not run back `agy` (avoid flash windows).
                    if p.reads_auth_on_cache_hit() {
                        let auth = check_auth(std::path::PathBuf::from(current_path)).await;
                        info.logged_in = auth.as_ref().map(|a| a.logged_in);
                        info.login_expires_at = auth.and_then(|a| a.expires_at);
                    }
                    return info;
                }
            }

            // 2. Complete the requirements with `path`, except when the check must start after registration.
            match self.join_or_lead(slot, &path, refresh) {
                ProbeRole::Wait(mut rx) => {
                    if let Some(info) = wait_in_flight(&mut rx).await {
                        return info;
                    }
                    // The lead slider is panicked or canceled before the result is sent: return to the loop.
                    continue;
                }
                ProbeRole::Lead { flight_id, tx } => {
                    let fut = probe(p, path.clone());
                    let slot_arc = Arc::clone(slot);
                    let expected_path = path.clone();
                    let handle = tokio::spawn(async move {
                        let mut in_flight_guard = InFlightGuard {
                            slot: Arc::clone(&slot_arc),
                            id: flight_id,
                            tx,
                            completed: false,
                        };
                        let probe_res = fut.await;
                        let info = store_probe(
                            &slot_arc,
                            flight_id,
                            refresh,
                            expected_path.as_deref(),
                            &probe_res,
                        );
                        // No update is needed if all refresh waiters have left.
                        let _ = in_flight_guard.tx.send(Some(info.clone()));
                        in_flight_guard.completed = true;
                        info
                    });

                    match handle.await {
                        Ok(info) => return info,
                        Err(err) if err.is_panic() => {
                            std::panic::resume_unwind(err.into_panic());
                        }
                        Err(_) => continue,
                    }
                }
            }
        }
    }
}

#[derive(Deserialize)]
pub(super) struct ProvidersQuery {
    /// `1` deletes the cache and re-rounds the commands.
    #[serde(default)]
    refresh: u8,
}

/// Claude's CLI, Antigravity and Codex on the machine: tracks, versions, suggested models.
pub(super) async fn providers(
    State(cache): State<Arc<ProviderCache>>,
    Query(q): Query<ProvidersQuery>,
) -> ApiResult {
    let refresh = if q.refresh != 0 {
        ProviderRefresh::Refresh
    } else {
        ProviderRefresh::Cached
    };
    let (c, a, x) = tokio::join!(
        cache.provider_info(Provider::Claude, refresh),
        cache.provider_info(Provider::Antigravity, refresh),
        cache.provider_info(Provider::Codex, refresh),
    );
    Ok(Json(json!([c, a, x])))
}

/// Account limits of one provider, so a slow CLI does not delay the others.
pub(super) async fn provider_usage(
    Path(provider): Path<String>,
    Query(q): Query<ProvidersQuery>,
) -> ApiResult {
    let provider = Provider::parse(&provider)?;
    let usage = crate::agents::usage::read(provider, q.refresh != 0).await;
    Ok(Json(json!(usage)))
}

/// Probe is back to a provider (`claude`/`antigravity`/`codex`).
/// end-insert, so you don't have to run all three CLIs again.
pub(super) async fn refresh_provider(
    State(cache): State<Arc<ProviderCache>>,
    Path(provider): Path<String>,
) -> ApiResult {
    let p = Provider::parse(&provider)?;
    let info = cache.provider_info(p, ProviderRefresh::Supersede).await;
    Ok(Json(json!(info)))
}
