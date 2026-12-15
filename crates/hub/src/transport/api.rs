//! Management API for the desktop app and the `strix` CLI.
//! The Hub serves it over HTTP.

use std::{
    path::PathBuf,
    sync::{
        Arc, LazyLock, Mutex,
        atomic::{AtomicU64, Ordering},
    },
};

use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, Path, Query, State},
    http::{StatusCode, header},
    response::{IntoResponse, Response},
    routing::{delete, get, post},
};
use base64::Engine;
use serde::Deserialize;
use serde_json::json;

use crate::{
    agents::Provider,
    hub::{Hub, RoomNotFound},
    permissions::RoomPermissionMode,
};

pub fn router(hub: Arc<Hub>) -> Router {
    router_with_provider_cache(hub, Arc::clone(&PROVIDERS_CACHE))
}

fn router_with_provider_cache(hub: Arc<Hub>, cache: Arc<ProviderCache>) -> Router {
    Router::new()
        .route("/rooms", get(list_rooms).post(create_room))
        .route("/rooms/{code}", get(room).delete(delete_room))
        .route("/rooms/{code}/name", post(rename_room))
        .route("/rooms/{code}/messages", get(messages).post(say))
        .route("/rooms/{code}/writer", post(set_writer))
        .route("/rooms/{code}/master", post(set_master))
        .route("/rooms/{code}/tasks", get(room_tasks))
        .route("/tasks/{id}", post(task_action))
        .route("/rooms/{code}/pin", post(set_pinned))
        .route(
            "/rooms/{code}/permission-mode",
            post(set_permission_mode).delete(clear_full_access),
        )
        .route("/rooms/{code}/env", get(env))
        .route("/rooms/{code}/env/refresh", post(refresh_env))
        .route("/rooms/{code}/prs", post(link_pr))
        .route(
            "/rooms/{code}/files",
            get(files)
                .post(upload_file)
                .layer(DefaultBodyLimit::max(40 * 1024 * 1024)),
        )
        .route("/rooms/{code}/files/{id}", delete(delete_file))
        .route("/files/{id}", get(file_content))
        .route("/rooms/{code}/canvas", get(canvas))
        .route("/rooms/{code}/canvas/comments", post(canvas_comment))
        .route("/rooms/{code}/canvas/{page}/{file}", get(canvas_file))
        .route("/rooms/{code}/agents", post(launch_agent))
        .merge(
            Router::new()
                .route("/providers", get(providers))
                .route("/providers/{provider}/refresh", post(refresh_provider))
                .with_state(cache),
        )
        .route("/labels", get(list_labels).post(create_label))
        .route("/room-defaults", get(room_defaults))
        .route("/roles", get(roles).post(create_role))
        .route("/roles/library", get(role_library).post(add_library_role))
        .route("/roles/{id}", post(update_role))
        .route("/members/{id}/restart", post(restart_agent))
        .route("/members/{id}/resume", post(resume_agent))
        .route("/members/{id}/role", post(assign_role))
        .route("/members/{id}/labels", post(update_member_labels))
        .route("/members/{id}/remove", post(remove_member))
        .route("/handoffs/{id}", post(decide_handoff))
        .route("/rooms/{code}/permissions", get(permissions))
        .route("/permissions/{id}", post(decide_permission))
        .route("/projects/{id}/permission-rules", get(permission_rules))
        .route("/permission-rules/{id}", delete(revoke_permission_rule))
        .with_state(hub)
}

struct ApiError(anyhow::Error);

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let status = if self.0.is::<RoomNotFound>() {
            StatusCode::NOT_FOUND
        } else {
            StatusCode::BAD_REQUEST
        };
        (status, Json(json!({"error": self.0.to_string()}))).into_response()
    }
}

impl<E: Into<anyhow::Error>> From<E> for ApiError {
    fn from(e: E) -> Self {
        Self(e.into())
    }
}

type ApiResult = Result<Json<serde_json::Value>, ApiError>;

#[derive(Deserialize)]
struct NewRoom {
    #[serde(default)]
    name: String,
    #[serde(default)]
    goal: String,
    folder: Option<String>,
    #[serde(default = "review")]
    mode: String,
}

fn review() -> String {
    "review".into()
}

async fn create_room(State(h): State<Arc<Hub>>, Json(v): Json<serde_json::Value>) -> ApiResult {
    if let Some(providers_val) = v.get("providers").filter(|p| !p.is_null()) {
        let folder = v
            .get("folder")
            .and_then(|f| f.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| anyhow::anyhow!("A label-based room needs a project folder"))?;
        let providers: Vec<crate::hub::NewRoomProvider> =
            serde_json::from_value(providers_val.clone())?;
        return Ok(Json(json!(h.create_labels_room(folder, &providers)?)));
    }
    let r: NewRoom = serde_json::from_value(v)?;
    Ok(Json(json!(h.create_room(
        &r.name,
        &r.goal,
        r.folder.as_deref(),
        &r.mode
    )?)))
}

async fn list_rooms(State(h): State<Arc<Hub>>) -> ApiResult {
    Ok(Json(json!(h.list_rooms()?)))
}

async fn room(State(h): State<Arc<Hub>>, Path(code): Path<String>) -> ApiResult {
    let (mut room, access) = h.room_full_access_state(&code)?;
    let base_permission_mode = room.permission_mode;
    if access.active {
        room.permission_mode = Some(RoomPermissionMode::FullAccess);
    }
    let members = h.members(&code)?;
    let mut notices =
        Hub::permission_mode_messages(&members, RoomPermissionMode::availability_notice)
            .into_iter()
            .collect::<std::collections::HashMap<_, _>>();
    if members.iter().any(|member| {
        member.launched
            && Provider::parse(&member.app).is_ok_and(|provider| {
                RoomPermissionMode::Auto.uses_isolation(provider, member.isolated)
            })
    }) {
        let auto = notices.entry(RoomPermissionMode::Auto).or_default();
        auto.push("Isolated Antigravity sessions in Auto support ordinary writes only. Commands and deletions are blocked.");
        if let Some(reason) = crate::agents::antigravity_review_unavailable_reason() {
            auto.push(reason);
            auto.push("Restore the isolated environment to resume, or select Auto and use Restart to start a new standard session.");
        }
    }
    Ok(Json(json!({
        "room": room,
        "base_permission_mode": base_permission_mode,
        "full_access_session": access.active,
        "full_access_eligible_member_ids": access.eligible_member_ids,
        "permission_mode_limits": Hub::permission_mode_messages(&members, RoomPermissionMode::unsupported_reason)
            .into_iter().collect::<std::collections::HashMap<_, _>>(),
        "permission_mode_notices": notices,
        "members": members,
        "handoffs": h.handoffs(&code)?,
        // null = enough RAM; the value is that Strix is pausing to open the new turn.
        "memory_pause": h.memory_pause(),
    })))
}

#[derive(Deserialize)]
struct RenameRoom {
    name: String,
}

async fn rename_room(
    State(h): State<Arc<Hub>>,
    Path(code): Path<String>,
    Json(request): Json<RenameRoom>,
) -> ApiResult {
    Ok(Json(json!(h.rename_room(&code, &request.name)?)))
}

async fn delete_room(State(h): State<Arc<Hub>>, Path(code): Path<String>) -> ApiResult {
    // Its own task: a client that disconnects must not skip the cleanup after the commit.
    tokio::spawn(async move { h.delete_room(&code).await }).await??;
    Ok(Json(json!({"ok": true})))
}

#[derive(Deserialize)]
struct SetPermissionMode {
    permission_mode: RoomPermissionMode,
    #[serde(default)]
    confirm_full_access: bool,
}

async fn set_permission_mode(
    State(h): State<Arc<Hub>>,
    Path(code): Path<String>,
    headers: axum::http::HeaderMap,
    Json(request): Json<SetPermissionMode>,
) -> ApiResult {
    match request.permission_mode {
        RoomPermissionMode::Auto => {
            h.set_room_permission_mode(&code, request.permission_mode)?;
        }
        RoomPermissionMode::FullAccess => {
            if !request.confirm_full_access {
                return Err(anyhow::anyhow!("Confirm Full access for this room").into());
            }
            if !headers
                .get("x-strix-owner")
                .and_then(|value| value.to_str().ok())
                .is_some_and(|key| h.is_owner_key(key))
            {
                return Err(anyhow::anyhow!(
                    "Full access can only be enabled from the Strix desktop app running this Hub"
                )
                .into());
            }
            h.grant_full_access(&code)?;
        }
        RoomPermissionMode::Manual | RoomPermissionMode::AcceptEdits => {
            return Err(anyhow::anyhow!("Choose Auto or Full access").into());
        }
    }
    Ok(Json(json!({"permission_mode": request.permission_mode})))
}

async fn clear_full_access(State(h): State<Arc<Hub>>, Path(code): Path<String>) -> ApiResult {
    let mode = h.clear_full_access(&code)?;
    Ok(Json(json!({"permission_mode": mode})))
}

#[derive(Deserialize)]
struct After {
    #[serde(default)]
    after: i64,
}

async fn messages(
    State(h): State<Arc<Hub>>,
    Path(code): Path<String>,
    Query(a): Query<After>,
) -> ApiResult {
    Ok(Json(json!(h.messages(&code, a.after)?)))
}

#[derive(Deserialize)]
struct Say {
    #[serde(default)]
    text: String,
    #[serde(default)]
    attachment_ids: Vec<i64>,
}

/// User's message board: post messages to the room (file attached if available).
async fn say(State(h): State<Arc<Hub>>, Path(code): Path<String>, Json(s): Json<Say>) -> ApiResult {
    let id = h.post_user_with_attachments(&code, &s.text, &s.attachment_ids)?;
    Ok(Json(json!({"id": id})))
}

#[derive(Deserialize)]
struct Writer {
    /// null = everyone is filed
    member_id: Option<i64>,
}

async fn set_writer(
    State(h): State<Arc<Hub>>,
    Path(code): Path<String>,
    Json(w): Json<Writer>,
) -> ApiResult {
    h.set_writer(&code, w.member_id)?;
    Ok(Json(json!({"ok": true})))
}

#[derive(Deserialize)]
struct Pin {
    pinned: bool,
}

async fn set_pinned(
    State(h): State<Arc<Hub>>,
    Path(code): Path<String>,
    Json(p): Json<Pin>,
) -> ApiResult {
    h.set_pinned(&code, p.pinned)?;
    Ok(Json(json!({"ok": true})))
}

#[derive(Deserialize)]
struct Role {
    /// role name; empty = Just observe
    role: Option<String>,
}

async fn assign_role(
    State(h): State<Arc<Hub>>,
    Path(id): Path<i64>,
    Json(r): Json<Role>,
) -> ApiResult {
    h.assign_role(id, r.role.as_deref())?;
    Ok(Json(json!({"ok": true})))
}

#[derive(Deserialize)]
struct Decision {
    approve: bool,
}

async fn decide_handoff(
    State(h): State<Arc<Hub>>,
    Path(id): Path<i64>,
    Json(d): Json<Decision>,
) -> ApiResult {
    h.decide_handoff(id, d.approve)?;
    Ok(Json(json!({"ok": true})))
}

/// Requests for authorization by the agent in the room (waiting and decided).
async fn permissions(State(h): State<Arc<Hub>>, Path(code): Path<String>) -> ApiResult {
    Ok(Json(json!(h.permission_requests(&code)?)))
}

#[derive(Deserialize)]
struct PermissionDecision {
    /// Once, always, always_role or deny
    decision: String,
    /// User rule corrected; empty = use the proposed rule
    rule: Option<String>,
    note: Option<String>,
}

async fn decide_permission(
    State(h): State<Arc<Hub>>,
    Path(id): Path<i64>,
    Json(d): Json<PermissionDecision>,
) -> ApiResult {
    h.decide_permission(id, &d.decision, d.rule.as_deref(), d.note.as_deref())?;
    Ok(Json(json!({})))
}

/// The "always allow" rule is still in effect.
async fn permission_rules(State(h): State<Arc<Hub>>, Path(id): Path<i64>) -> ApiResult {
    Ok(Json(json!(h.permission_rules(id)?)))
}

/// Retrieve a rule; the Strix rule entered into the Antigravity configuration and remove it from that file.
async fn revoke_permission_rule(State(h): State<Arc<Hub>>, Path(id): Path<i64>) -> ApiResult {
    let r = h.revoke_rule(id)?;
    if r.provider == "antigravity"
        && !r.preexisting
        && r.written
        && let Err(e) = crate::agents::remove_agy_rule(&r.rule)
    {
        tracing::warn!(rule_id = id, %e, "Could not remove rule from the Antigravity configuration");
    }
    Ok(Json(json!({})))
}

async fn remove_member(State(h): State<Arc<Hub>>, Path(id): Path<i64>) -> ApiResult {
    h.remove_member(id)?;
    Ok(Json(json!({"ok": true})))
}

/// Reopening the old version of Agent Strix is open.
async fn resume_agent(State(h): State<Arc<Hub>>, Path(id): Path<i64>) -> ApiResult {
    h.resume_agent(id)?;
    Ok(Json(json!({"ok": true})))
}

async fn env(State(h): State<Arc<Hub>>, Path(code): Path<String>) -> ApiResult {
    Ok(Json(h.environment(&code)?))
}

/// Re-read git and PR right now.
async fn refresh_env(State(h): State<Arc<Hub>>, Path(code): Path<String>) -> ApiResult {
    let warning = crate::watch::refresh_room(&h, &crate::watch::Tools::find(), &code).await?;
    let mut env = h.environment(&code)?;
    env["warning"] = json!(warning);
    Ok(Json(env))
}

#[derive(Deserialize)]
struct LinkPr {
    /// PR number or GitHub PR link
    pr: String,
}

async fn link_pr(
    State(h): State<Arc<Hub>>,
    Path(code): Path<String>,
    Json(l): Json<LinkPr>,
) -> ApiResult {
    Ok(Json(json!({"linked": h.link_pr_user(&code, &l.pr)?})))
}

async fn files(State(h): State<Arc<Hub>>, Path(code): Path<String>) -> ApiResult {
    Ok(Json(json!(h.attachments(&code)?)))
}

#[derive(Deserialize)]
struct UploadFile {
    name: String,
    mime: Option<String>,
    data_base64: String,
}

async fn upload_file(
    State(h): State<Arc<Hub>>,
    Path(code): Path<String>,
    Json(f): Json<UploadFile>,
) -> ApiResult {
    let view = tokio::task::spawn_blocking(move || {
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(f.data_base64.trim())
            .map_err(|e| anyhow::anyhow!("Invalid file data: {e}"))?;
        h.upload_user_file(&code, &f.name, f.mime.as_deref(), &bytes)
    })
    .await??;
    Ok(Json(json!(view)))
}

/// Leave a file that the user uploaded but did not send.
async fn delete_file(
    State(h): State<Arc<Hub>>,
    Path((code, id)): Path<(String, i64)>,
) -> ApiResult {
    h.delete_unsent_file(&code, id)?;
    Ok(Json(json!({"ok": true})))
}

/// Header for content written by agent: not to run with origin, not to guess type.
pub const SANDBOX_CSP: &str = "sandbox allow-scripts; default-src 'none'; img-src data: blob:; style-src 'unsafe-inline'; script-src 'unsafe-inline'; font-src data:";

/// Header only accepts ASCII (marked names that both respond to error 500): `filename` instead of characters
/// Unlike `_`, `filename*` (RFC 6266) holds the actual name as a UTF-8 code percentage.
fn content_disposition(name: &str) -> String {
    let ascii: String = name
        .chars()
        .map(|c| match c {
            '"' | '\\' => '_',
            ' '..='~' => c,
            _ => '_',
        })
        .collect();
    let encoded: String = name
        .bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
                (b as char).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect();
    format!("inline; filename=\"{ascii}\"; filename*=UTF-8''{encoded}")
}

async fn file_content(
    State(h): State<Arc<Hub>>,
    Path(id): Path<i64>,
) -> Result<Response, ApiError> {
    let (name, mime, bytes) = h.attachment_content(id)?;
    Ok((
        [
            (header::CONTENT_TYPE, mime),
            (header::CONTENT_DISPOSITION, content_disposition(&name)),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff".into()),
            (header::CONTENT_SECURITY_POLICY, SANDBOX_CSP.into()),
        ],
        bytes,
    )
        .into_response())
}

async fn canvas(State(h): State<Arc<Hub>>, Path(code): Path<String>) -> ApiResult {
    Ok(Json(h.canvas(&code)?))
}

async fn canvas_file(
    State(h): State<Arc<Hub>>,
    Path((code, page, file)): Path<(String, String, String)>,
) -> Result<Response, ApiError> {
    let bytes = h.canvas_file(&code, &page, &file)?;
    Ok((
        [
            (header::CONTENT_TYPE, "text/html; charset=utf-8"),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
            (header::CONTENT_SECURITY_POLICY, SANDBOX_CSP),
            (header::CACHE_CONTROL, "no-store"),
        ],
        bytes,
    )
        .into_response())
}

#[derive(Deserialize)]
struct CanvasComment {
    page: String,
    file: String,
    selector: Option<String>,
    text: String,
    /// Comment receiving role; default Designer
    role: Option<String>,
}

async fn canvas_comment(
    State(h): State<Arc<Hub>>,
    Path(code): Path<String>,
    Json(c): Json<CanvasComment>,
) -> ApiResult {
    let id = h.canvas_comment(
        &code,
        &c.page,
        &c.file,
        c.selector.as_deref(),
        &c.text,
        c.role.as_deref(),
    )?;
    Ok(Json(json!({"id": id})))
}

#[derive(Deserialize)]
struct LaunchAgent {
    provider: String,
    role: String,
    model: Option<String>,
    effort: Option<String>,
}

#[derive(Deserialize)]
struct LaunchLabelsAgent {
    provider: String,
    #[serde(default)]
    label_ids: Vec<i64>,
    model: Option<String>,
    effort: Option<String>,
}

async fn launch_agent(
    State(h): State<Arc<Hub>>,
    Path(code): Path<String>,
    Json(v): Json<serde_json::Value>,
) -> ApiResult {
    if v.get("label_ids").is_some_and(|l| !l.is_null())
        || v.get("role").is_none_or(serde_json::Value::is_null)
    {
        let a: LaunchLabelsAgent = serde_json::from_value(v)?;
        let p = crate::agents::Provider::parse(&a.provider)?;
        let id = h.launch_labels_agent(
            &code,
            p,
            &a.label_ids,
            a.model.as_deref(),
            a.effort.as_deref(),
        )?;
        return Ok(Json(json!({"id": id})));
    }
    let a: LaunchAgent = serde_json::from_value(v)?;
    let p = crate::agents::Provider::parse(&a.provider)?;
    let id = h.launch_agent(&code, p, &a.role, a.model.as_deref(), a.effort.as_deref())?;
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
enum ProviderRefresh {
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
            let mut slot = self.slot.lock().unwrap_or_else(|e| e.into_inner());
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

static PROVIDERS_CACHE: LazyLock<Arc<ProviderCache>> =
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

impl ProviderCache {
    pub fn new() -> Self {
        Self::with_cli_resolver(crate::agents::find_cli)
    }

    fn with_cli_resolver(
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

    async fn provider_info(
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

    async fn provider_info_with<F, P, PFut, A, AFut>(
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
        use crate::agents::CliProbe;

        let slot = self.slot(p);
        loop {
            let path = find_path(p);

            // 1. When not pressing refresh and finding CLI, cache checking with `path` is limited.
            if refresh == ProviderRefresh::Cached
                && let Some(ref current_path) = path
            {
                let hit = {
                    let guard = slot.lock().unwrap_or_else(|e| e.into_inner());
                    guard
                        .cached
                        .as_ref()
                        .filter(|c| &c.path == current_path && c.at.elapsed() < ttl)
                        .map(|c| c.info.clone())
                };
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
            enum Action {
                Wait(tokio::sync::watch::Receiver<Option<crate::agents::CliInfo>>),
                Lead {
                    flight_id: u64,
                    tx: tokio::sync::watch::Sender<Option<crate::agents::CliInfo>>,
                },
            }

            let action = {
                let mut guard = slot.lock().unwrap_or_else(|e| e.into_inner());
                // Supersede only waits for another Supersede flight with the same path (the two requests to
                // approach each other after logging in); the flight usually may have read the old state.
                let joinable = guard.in_flight.as_ref().filter(|f| {
                    f.path == path && (refresh != ProviderRefresh::Supersede || f.supersede)
                });
                if let Some(existing) = joinable {
                    Action::Wait(existing.rx.clone())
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
                    Action::Lead { flight_id, tx }
                }
            };

            match action {
                Action::Wait(mut rx) => {
                    if let Some(info) = wait_in_flight(&mut rx).await {
                        return info;
                    }
                    // The lead slider is panicked or canceled before the result is sent: return to the loop.
                    continue;
                }
                Action::Lead { flight_id, tx } => {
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
                        let info = {
                            let mut guard = slot_arc.lock().unwrap_or_else(|e| e.into_inner());
                            let is_current =
                                guard.in_flight.as_ref().is_some_and(|f| f.id == flight_id);
                            let info = match &probe_res {
                                CliProbe::Ready(info) => {
                                    if is_current
                                        && let Some(ref probed_path) = info.path
                                        && expected_path.as_deref() == Some(probed_path.as_str())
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
                                            || guard.cached.as_ref().is_some_and(|c| {
                                                Some(c.path.as_str()) == expected_path.as_deref()
                                            }))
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
                        };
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
struct ProvidersQuery {
    /// `1` deletes the cache and re-rounds the commands.
    #[serde(default)]
    refresh: u8,
}

/// Claude's CLI, Antigravity and Codex on the machine: tracks, versions, suggested models.
async fn providers(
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

/// Probe is back to a provider (`claude`/`antigravity`/`codex`).
/// end-insert, so you don't have to run all three CLIs again.
async fn refresh_provider(
    State(cache): State<Arc<ProviderCache>>,
    Path(provider): Path<String>,
) -> ApiResult {
    let p = Provider::parse(&provider)?;
    let info = cache.provider_info(p, ProviderRefresh::Supersede).await;
    Ok(Json(json!(info)))
}

async fn roles(State(h): State<Arc<Hub>>) -> ApiResult {
    Ok(Json(json!(h.roles()?)))
}

#[derive(Deserialize)]
struct NewRole {
    name: String,
    instructions: String,
}

async fn create_role(State(h): State<Arc<Hub>>, Json(r): Json<NewRole>) -> ApiResult {
    Ok(Json(
        json!({"id": h.create_role(&r.name, &r.instructions)?}),
    ))
}

async fn role_library(State(h): State<Arc<Hub>>) -> ApiResult {
    Ok(Json(json!(h.role_library()?)))
}

#[derive(Deserialize)]
struct FromLibrary {
    id: String,
}

async fn add_library_role(State(h): State<Arc<Hub>>, Json(r): Json<FromLibrary>) -> ApiResult {
    Ok(Json(json!({"id": h.add_library_role(&r.id)?})))
}

#[derive(Deserialize)]
struct RoleText {
    instructions: String,
}

async fn update_role(
    State(h): State<Arc<Hub>>,
    Path(id): Path<i64>,
    Json(r): Json<RoleText>,
) -> ApiResult {
    h.update_role(id, &r.instructions)?;
    Ok(Json(json!({"ok": true})))
}

async fn restart_agent(State(h): State<Arc<Hub>>, Path(id): Path<i64>) -> ApiResult {
    h.restart_agent(id)?;
    Ok(Json(json!({"ok": true})))
}

async fn list_labels(State(h): State<Arc<Hub>>) -> ApiResult {
    Ok(Json(json!(h.list_labels()?)))
}

#[derive(Deserialize)]
struct NewLabel {
    name: String,
}

async fn create_label(State(h): State<Arc<Hub>>, Json(body): Json<NewLabel>) -> ApiResult {
    Ok(Json(json!(h.create_label(&body.name)?)))
}

async fn room_defaults(State(h): State<Arc<Hub>>) -> ApiResult {
    Ok(Json(json!(h.room_defaults()?)))
}

fn deserialize_double_option<'de, T, D>(de: D) -> Result<Option<Option<T>>, D::Error>
where
    T: serde::Deserialize<'de>,
    D: serde::Deserializer<'de>,
{
    serde::Deserialize::deserialize(de).map(Some)
}

#[derive(Deserialize)]
struct UpdateMemberLabels {
    label_ids: Vec<i64>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    model: Option<Option<String>>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    effort: Option<Option<String>>,
}

async fn update_member_labels(
    State(h): State<Arc<Hub>>,
    Path(id): Path<i64>,
    Json(body): Json<UpdateMemberLabels>,
) -> ApiResult {
    h.update_member_labels(
        id,
        &body.label_ids,
        body.model.as_ref().map(|o| o.as_deref()),
        body.effort.as_ref().map(|o| o.as_deref()),
    )?;
    Ok(Json(json!({"ok": true})))
}

#[derive(Deserialize)]
struct SetMaster {
    member_id: i64,
}

async fn set_master(
    State(h): State<Arc<Hub>>,
    Path(code): Path<String>,
    Json(body): Json<SetMaster>,
) -> ApiResult {
    h.set_master(&code, body.member_id)?;
    Ok(Json(json!({"ok": true})))
}

async fn room_tasks(State(h): State<Arc<Hub>>, Path(code): Path<String>) -> ApiResult {
    Ok(Json(json!(h.room_tasks(&code)?)))
}

#[derive(Deserialize)]
struct TaskAction {
    action: String,
}

async fn task_action(
    State(h): State<Arc<Hub>>,
    Path(id): Path<i64>,
    Json(body): Json<TaskAction>,
) -> ApiResult {
    h.task_action(id, &body.action)?;
    Ok(Json(json!({"ok": true})))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn upload_yields_while_waiting_for_the_files_lock() {
        let project = tempfile::tempdir().unwrap();
        let hub = Arc::new(Hub::new(
            crate::db::open_in_memory().unwrap(),
            "http://127.0.0.1:7777",
        ));
        let room = hub
            .create_room("", "upload", project.path().to_str(), "review")
            .unwrap();
        let (locked, ready) = tokio::sync::oneshot::channel();
        let (release, wait) = std::sync::mpsc::channel();
        let owner = hub.clone();
        let holder = tokio::task::spawn_blocking(move || {
            let _guard = owner.files.lock().unwrap();
            locked.send(()).unwrap();
            // Bound the wait even if a regression blocks the single runtime thread.
            wait.recv_timeout(std::time::Duration::from_secs(5))
        });
        ready.await.unwrap();
        let upload = upload_file(
            State(hub),
            Path(room.code),
            Json(UploadFile {
                name: "test.txt".into(),
                mime: None,
                data_base64: "eA==".into(),
            }),
        );
        tokio::pin!(upload);
        tokio::select! {
            biased;
            _ = &mut upload => panic!("upload did not yield while the files lock was held"),
            _ = std::future::ready(()) => release.send(()).unwrap(),
        }
        holder.await.unwrap().unwrap();
        assert!(upload.await.is_ok());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn upload_file_and_send_message_route_works() {
        let proj = tempfile::tempdir().unwrap();
        let hub = Arc::new(Hub::new(
            crate::db::open_in_memory().unwrap(),
            "http://127.0.0.1:7777",
        ));
        let room = hub
            .create_room("", "upload", Some(proj.path().to_str().unwrap()), "review")
            .unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, router(hub)).await.unwrap() });
        let code = room.code.clone();
        let (uploaded, msgs): (serde_json::Value, serde_json::Value) =
            tokio::task::spawn_blocking(move || {
                // Greater than the default body limit of 2 MB of axum.
                let b64 =
                    base64::engine::general_purpose::STANDARD.encode(vec![7u8; 3 * 1024 * 1024]);
                let up: serde_json::Value =
                    ureq::post(&format!("http://{addr}/rooms/{code}/files"))
                        .send_json(
                            json!({ "name": "image", "mime": "image/png", "data_base64": b64 }),
                        )
                        .unwrap()
                        .body_mut()
                        .read_json()
                        .unwrap();
                let aid = up["id"].as_i64().unwrap();
                let _: serde_json::Value =
                    ureq::post(&format!("http://{addr}/rooms/{code}/messages"))
                        .send_json(
                            json!({ "text": "See the attached image", "attachment_ids": [aid] }),
                        )
                        .unwrap()
                        .body_mut()
                        .read_json()
                        .unwrap();
                let ms: serde_json::Value =
                    ureq::get(&format!("http://{addr}/rooms/{code}/messages?after=0"))
                        .call()
                        .unwrap()
                        .body_mut()
                        .read_json()
                        .unwrap();
                let spare: serde_json::Value =
                    ureq::post(&format!("http://{addr}/rooms/{code}/files"))
                        .send_json(json!({ "name": "bo.txt", "data_base64": "Ym8=" }))
                        .unwrap()
                        .body_mut()
                        .read_json()
                        .unwrap();
                ureq::delete(&format!("http://{addr}/rooms/{code}/files/{}", spare["id"]))
                    .call()
                    .unwrap();
                (up, ms)
            })
            .await
            .unwrap();
        assert_eq!(uploaded["name"], "image.png");
        let last = msgs.as_array().unwrap().last().unwrap();
        assert_eq!(last["body"], "See the attached image");
        assert_eq!(last["attachments"][0]["name"], "image.png");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn file_content_serves_non_ascii_names() {
        let proj = tempfile::tempdir().unwrap();
        let hub = Arc::new(Hub::new(
            crate::db::open_in_memory().unwrap(),
            "http://127.0.0.1:7777",
        ));
        let room = hub
            .create_room(
                "",
                "Filenames",
                Some(proj.path().to_str().unwrap()),
                "review",
            )
            .unwrap();
        let files: Vec<(i64, String)> = ["Ảnh.png", "báo cáo.txt", "画像.png", "a\u{202f}b.png"]
            .iter()
            .map(|n| {
                let v = hub
                    .upload_user_file(&room.code, n, None, b"noi dung")
                    .unwrap();
                (v.id, v.name)
            })
            .collect();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, router(hub)).await.unwrap() });
        tokio::task::spawn_blocking(move || {
            for (id, name) in files {
                let mut r = ureq::get(&format!("http://{addr}/files/{id}"))
                    .call()
                    .unwrap_or_else(|e| panic!("{name}: {e}"));
                let disposition = r.headers()["content-disposition"]
                    .to_str()
                    .unwrap()
                    .to_string();
                assert!(
                    disposition.contains("filename*=UTF-8''"),
                    "{name}: {disposition}"
                );
                assert_eq!(r.body_mut().read_to_vec().unwrap(), b"noi dung", "{name}");
            }
        })
        .await
        .unwrap();
        assert_eq!(
            content_disposition("báo \"cáo\".txt"),
            "inline; filename=\"b_o _c_o_.txt\"; filename*=UTF-8''b%C3%A1o%20%22c%C3%A1o%22.txt"
        );
    }

    fn make_cli_info(
        p: crate::agents::Provider,
        path: Option<&str>,
        version: Option<&str>,
        logged_in: Option<bool>,
        login_expires_at: Option<&str>,
    ) -> crate::agents::CliInfo {
        crate::agents::CliInfo {
            provider: p,
            path: path.map(String::from),
            version: version.map(String::from),
            models: crate::agents::default_models(p)
                .into_iter()
                .map(String::from)
                .collect(),
            logged_in,
            login_expires_at: login_expires_at.map(String::from),
        }
    }

    #[tokio::test]
    async fn caches_ready_provider_independently_from_not_found_provider() {
        use crate::agents::{CliProbe, Provider};
        use std::sync::atomic::AtomicUsize;

        let cache = ProviderCache::new();
        let claude_probes = Arc::new(AtomicUsize::new(0));
        let agy_probes = Arc::new(AtomicUsize::new(0));
        let ttl = std::time::Duration::from_secs(60);

        let run = |p: Provider, claude_n: &Arc<AtomicUsize>, agy_n: &Arc<AtomicUsize>| {
            let claude_n = Arc::clone(claude_n);
            let agy_n = Arc::clone(agy_n);
            cache.provider_info_with(
                p,
                ProviderRefresh::Cached,
                ttl,
                |prov| match prov {
                    Provider::Claude => Some("/a/claude".into()),
                    Provider::Antigravity | Provider::Codex => None,
                },
                move |prov, path| {
                    let claude_n = Arc::clone(&claude_n);
                    let agy_n = Arc::clone(&agy_n);
                    async move {
                        match prov {
                            Provider::Claude => {
                                claude_n.fetch_add(1, Ordering::SeqCst);
                                CliProbe::Ready(make_cli_info(
                                    prov,
                                    path.as_deref(),
                                    Some("1.0.0"),
                                    Some(true),
                                    None,
                                ))
                            }
                            Provider::Antigravity | Provider::Codex => {
                                agy_n.fetch_add(1, Ordering::SeqCst);
                                CliProbe::NotFound(make_cli_info(prov, None, None, None, None))
                            }
                        }
                    }
                },
                |_| async {
                    Some(crate::agents::AuthStatus {
                        logged_in: true,
                        expires_at: None,
                    })
                },
            )
        };

        let c1 = run(Provider::Claude, &claude_probes, &agy_probes).await;
        let a1 = run(Provider::Antigravity, &claude_probes, &agy_probes).await;
        assert_eq!(c1.version.as_deref(), Some("1.0.0"));
        assert_eq!(a1.path, None);
        assert_eq!(claude_probes.load(Ordering::SeqCst), 1);
        assert_eq!(agy_probes.load(Ordering::SeqCst), 1);

        // Second call: Claude hit the cache, Antigravity uninstalled still scanning.
        let c2 = run(Provider::Claude, &claude_probes, &agy_probes).await;
        let a2 = run(Provider::Antigravity, &claude_probes, &agy_probes).await;
        assert_eq!(c2.version.as_deref(), Some("1.0.0"));
        assert_eq!(a2.path, None);
        assert_eq!(claude_probes.load(Ordering::SeqCst), 1);
        assert_eq!(agy_probes.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn does_not_cache_not_found_or_failed_probes() {
        use crate::agents::{CliProbe, Provider};
        use std::sync::atomic::AtomicUsize;

        let cache = ProviderCache::new();
        let probes = Arc::new(AtomicUsize::new(0));
        let ttl = std::time::Duration::from_secs(60);

        for attempt in 1..=3 {
            let probes_ref = Arc::clone(&probes);
            let info = cache
                .provider_info_with(
                    Provider::Antigravity,
                    ProviderRefresh::Cached,
                    ttl,
                    |_| Some("/bin/agy".into()),
                    move |prov, path| {
                        let probes_ref = Arc::clone(&probes_ref);
                        async move {
                            let n = probes_ref.fetch_add(1, Ordering::SeqCst) + 1;
                            if n < 3 {
                                CliProbe::Failed(make_cli_info(
                                    prov,
                                    path.as_deref(),
                                    None,
                                    None,
                                    None,
                                ))
                            } else {
                                CliProbe::Ready(make_cli_info(
                                    prov,
                                    path.as_deref(),
                                    Some("2.0.0"),
                                    None,
                                    None,
                                ))
                            }
                        }
                    },
                    |_| async { None },
                )
                .await;
            if attempt < 3 {
                assert_eq!(info.version, None);
            } else {
                assert_eq!(info.version.as_deref(), Some("2.0.0"));
            }
            assert_eq!(probes.load(Ordering::SeqCst), attempt);
        }

        // Four times after Ready: hit the cache, no probe.
        let probes_ref = Arc::clone(&probes);
        let cached = cache
            .provider_info_with(
                Provider::Antigravity,
                ProviderRefresh::Cached,
                ttl,
                |_| Some("/bin/agy".into()),
                move |prov, path| {
                    let probes_ref = Arc::clone(&probes_ref);
                    async move {
                        probes_ref.fetch_add(1, Ordering::SeqCst);
                        CliProbe::Ready(make_cli_info(
                            prov,
                            path.as_deref(),
                            Some("9.9.9"),
                            None,
                            None,
                        ))
                    }
                },
                |_| async { None },
            )
            .await;
        assert_eq!(cached.version.as_deref(), Some("2.0.0"));
        assert_eq!(probes.load(Ordering::SeqCst), 3);
    }

    #[tokio::test]
    async fn changing_cli_path_invalidates_previous_cache() {
        use crate::agents::{CliProbe, Provider};
        use std::sync::atomic::AtomicUsize;

        let cache = ProviderCache::new();
        let probes = Arc::new(AtomicUsize::new(0));
        let current_path = Arc::new(Mutex::new("/a/claude".to_string()));
        let ttl = std::time::Duration::from_secs(60);

        let call = |path_lock: &Arc<Mutex<String>>, probes: &Arc<AtomicUsize>| {
            let path_lock = Arc::clone(path_lock);
            let probes = Arc::clone(probes);
            cache.provider_info_with(
                Provider::Claude,
                ProviderRefresh::Cached,
                ttl,
                move |_| Some(path_lock.lock().unwrap().clone()),
                move |prov, path| {
                    let probes = Arc::clone(&probes);
                    async move {
                        probes.fetch_add(1, Ordering::SeqCst);
                        let ver = match path.as_deref() {
                            Some("/a/claude") => "1.0-a",
                            Some("/b/claude") => "2.0-b",
                            _ => "unknown",
                        };
                        CliProbe::Ready(make_cli_info(
                            prov,
                            path.as_deref(),
                            Some(ver),
                            Some(true),
                            None,
                        ))
                    }
                },
                |_| async {
                    Some(crate::agents::AuthStatus {
                        logged_in: true,
                        expires_at: None,
                    })
                },
            )
        };

        let r1 = call(&current_path, &probes).await;
        assert_eq!(r1.path.as_deref(), Some("/a/claude"));
        assert_eq!(r1.version.as_deref(), Some("1.0-a"));
        assert_eq!(probes.load(Ordering::SeqCst), 1);

        // Switching to `/b/claude`: have to skip the old cache of `/a/claude`.
        *current_path.lock().unwrap() = "/b/claude".to_string();
        let r2 = call(&current_path, &probes).await;
        assert_eq!(r2.path.as_deref(), Some("/b/claude"));
        assert_eq!(r2.version.as_deref(), Some("2.0-b"));
        assert_eq!(probes.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn refresh_bypasses_cache_and_clears_stale_entry_on_failure() {
        use crate::agents::{CliProbe, Provider};
        use std::sync::atomic::AtomicUsize;

        let cache = ProviderCache::new();
        let probes = Arc::new(AtomicUsize::new(0));
        let ttl = std::time::Duration::from_secs(60);

        let fetch = |refresh: ProviderRefresh, fail: bool, probes: &Arc<AtomicUsize>| {
            let probes = Arc::clone(probes);
            cache.provider_info_with(
                Provider::Antigravity,
                refresh,
                ttl,
                |_| Some("/bin/agy".into()),
                move |prov, path| {
                    let probes = Arc::clone(&probes);
                    async move {
                        let n = probes.fetch_add(1, Ordering::SeqCst) + 1;
                        if fail {
                            CliProbe::Failed(make_cli_info(prov, path.as_deref(), None, None, None))
                        } else {
                            CliProbe::Ready(make_cli_info(
                                prov,
                                path.as_deref(),
                                Some(&format!("v{n}")),
                                None,
                                None,
                            ))
                        }
                    }
                },
                |_| async { None },
            )
        };

        let first = fetch(ProviderRefresh::Cached, false, &probes).await;
        assert_eq!(first.version.as_deref(), Some("v1"));

        // `refresh=true` omits the cache and updates the new version.
        let refreshed = fetch(ProviderRefresh::Refresh, false, &probes).await;
        assert_eq!(refreshed.version.as_deref(), Some("v2"));
        assert_eq!(probes.load(Ordering::SeqCst), 2);

        // If `refresh=true` fails: do not return the old cache on the regular call later.
        let failed = fetch(ProviderRefresh::Refresh, true, &probes).await;
        assert_eq!(failed.version, None);
        assert_eq!(probes.load(Ordering::SeqCst), 3);

        let after_failure = fetch(ProviderRefresh::Cached, false, &probes).await;
        assert_eq!(after_failure.version.as_deref(), Some("v4"));
        assert_eq!(probes.load(Ordering::SeqCst), 4);
    }

    #[tokio::test]
    async fn cache_hit_refreshes_claude_auth_only_for_claude() {
        use crate::agents::{AuthStatus, CliProbe, Provider};
        use std::sync::atomic::{AtomicBool, AtomicUsize};

        let cache = ProviderCache::new();
        let probes = Arc::new(AtomicUsize::new(0));
        let auth_calls = Arc::new(AtomicUsize::new(0));
        let logged_in_flag = Arc::new(AtomicBool::new(false));
        let ttl = std::time::Duration::from_secs(60);

        let run = |p: Provider| {
            let probes = Arc::clone(&probes);
            let auth_calls = Arc::clone(&auth_calls);
            let logged_in_flag = Arc::clone(&logged_in_flag);
            cache.provider_info_with(
                p,
                ProviderRefresh::Cached,
                ttl,
                |prov| match prov {
                    Provider::Claude => Some("/bin/claude".into()),
                    Provider::Antigravity | Provider::Codex => Some("/bin/agy".into()),
                },
                move |prov, path| {
                    let probes = Arc::clone(&probes);
                    async move {
                        probes.fetch_add(1, Ordering::SeqCst);
                        CliProbe::Ready(make_cli_info(
                            prov,
                            path.as_deref(),
                            Some("1.0.0"),
                            (prov == Provider::Claude).then_some(false),
                            None,
                        ))
                    }
                },
                move |_| {
                    let auth_calls = Arc::clone(&auth_calls);
                    let logged_in_flag = Arc::clone(&logged_in_flag);
                    async move {
                        auth_calls.fetch_add(1, Ordering::SeqCst);
                        let li = logged_in_flag.load(Ordering::SeqCst);
                        Some(AuthStatus {
                            logged_in: li,
                            expires_at: li.then(|| "2030-01-01T00:00:00Z".to_string()),
                        })
                    }
                },
            )
        };

        // The first time: both miss cache.
        let c1 = run(Provider::Claude).await;
        let a1 = run(Provider::Antigravity).await;
        assert_eq!(c1.logged_in, Some(false));
        assert_eq!(a1.logged_in, None);
        assert_eq!(probes.load(Ordering::SeqCst), 2);
        assert_eq!(auth_calls.load(Ordering::SeqCst), 0);

        // The user is logged in; the next call hits cache: Claude asks again, Antigravity.
        logged_in_flag.store(true, Ordering::SeqCst);
        let c2 = run(Provider::Claude).await;
        let a2 = run(Provider::Antigravity).await;
        assert_eq!(c2.logged_in, Some(true));
        assert_eq!(c2.login_expires_at.as_deref(), Some("2030-01-01T00:00:00Z"));
        assert_eq!(a2.logged_in, None);
        assert_eq!(probes.load(Ordering::SeqCst), 2);
        assert_eq!(auth_calls.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn deduplicates_concurrent_miss_and_concurrent_refresh_per_provider() {
        use crate::agents::{CliProbe, Provider};
        use std::sync::atomic::AtomicUsize;

        let cache = Arc::new(ProviderCache::new());
        let probes = Arc::new(AtomicUsize::new(0));
        let entered = Arc::new(tokio::sync::Notify::new());
        let release = Arc::new(tokio::sync::Notify::new());
        let ttl = std::time::Duration::from_secs(60);

        let spawn_req = |refresh: ProviderRefresh| {
            let cache = Arc::clone(&cache);
            let probes = Arc::clone(&probes);
            let entered = Arc::clone(&entered);
            let release = Arc::clone(&release);
            tokio::spawn(async move {
                cache
                    .provider_info_with(
                        Provider::Claude,
                        refresh,
                        ttl,
                        |_| Some("/bin/claude".into()),
                        move |prov, path| {
                            let probes = Arc::clone(&probes);
                            let entered = Arc::clone(&entered);
                            let release = Arc::clone(&release);
                            async move {
                                let n = probes.fetch_add(1, Ordering::SeqCst) + 1;
                                entered.notify_one();
                                release.notified().await;
                                CliProbe::Ready(make_cli_info(
                                    prov,
                                    path.as_deref(),
                                    Some(&format!("v{n}")),
                                    Some(true),
                                    None,
                                ))
                            }
                        },
                        |_| async { None },
                    )
                    .await
            })
        };

        // Two requests simultaneously encounter the cache miss -> probe running correctly once.
        let h1 = spawn_req(ProviderRefresh::Cached);
        entered.notified().await;
        let h2 = spawn_req(ProviderRefresh::Cached);
        tokio::task::yield_now().await;
        assert_eq!(probes.load(Ordering::SeqCst), 1);
        release.notify_waiters();
        let (r1, r2) = tokio::join!(h1, h2);
        assert_eq!(r1.unwrap().version.as_deref(), Some("v1"));
        assert_eq!(r2.unwrap().version.as_deref(), Some("v1"));
        assert_eq!(probes.load(Ordering::SeqCst), 1);

        // Two requests simultaneously send `refresh=1` -> probe running correctly one more time.
        let h3 = spawn_req(ProviderRefresh::Refresh);
        entered.notified().await;
        let h4 = spawn_req(ProviderRefresh::Refresh);
        tokio::task::yield_now().await;
        assert_eq!(probes.load(Ordering::SeqCst), 2);
        release.notify_waiters();
        let (r3, r4) = tokio::join!(h3, h4);
        assert_eq!(r3.unwrap().version.as_deref(), Some("v2"));
        assert_eq!(r4.unwrap().version.as_deref(), Some("v2"));
        assert_eq!(probes.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn concurrent_supersede_requests_share_one_probe() {
        use crate::agents::{CliProbe, Provider};
        use std::sync::atomic::AtomicUsize;

        let cache = Arc::new(ProviderCache::new());
        let probes = Arc::new(AtomicUsize::new(0));
        let entered = Arc::new(tokio::sync::Notify::new());
        let release = Arc::new(tokio::sync::Notify::new());
        let ttl = std::time::Duration::from_secs(60);

        let spawn_req = || {
            let cache = Arc::clone(&cache);
            let probes = Arc::clone(&probes);
            let entered = Arc::clone(&entered);
            let release = Arc::clone(&release);
            tokio::spawn(async move {
                cache
                    .provider_info_with(
                        Provider::Antigravity,
                        ProviderRefresh::Supersede,
                        ttl,
                        |_| Some("/bin/agy".into()),
                        move |prov, path| {
                            let probes = Arc::clone(&probes);
                            let entered = Arc::clone(&entered);
                            let release = Arc::clone(&release);
                            async move {
                                let n = probes.fetch_add(1, Ordering::SeqCst) + 1;
                                entered.notify_one();
                                release.notified().await;
                                CliProbe::Ready(make_cli_info(
                                    prov,
                                    path.as_deref(),
                                    Some(&format!("v{n}")),
                                    Some(true),
                                    None,
                                ))
                            }
                        },
                        |_| async { None },
                    )
                    .await
            })
        };

        let h1 = spawn_req();
        entered.notified().await;
        let h2 = spawn_req();
        tokio::task::yield_now().await;
        tokio::task::yield_now().await;
        assert_eq!(probes.load(Ordering::SeqCst), 1);
        release.notify_waiters();
        let (r1, r2) = tokio::join!(h1, h2);
        assert_eq!(r1.unwrap().version.as_deref(), Some("v1"));
        assert_eq!(r2.unwrap().version.as_deref(), Some("v1"));
        assert_eq!(probes.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn agy_probe_after_login_supersedes_in_flight_result() {
        use crate::agents::{CliProbe, Provider};
        use std::time::Duration;
        use tokio::sync::oneshot;

        let cache = Arc::new(ProviderCache::new());
        let ttl = Duration::from_secs(60);
        let find_path = |_| Some("/bin/agy".into());
        let (started, wait_for_start) = oneshot::channel();
        let (release, wait_for_release) = oneshot::channel();
        let old_cache = Arc::clone(&cache);
        let old = tokio::spawn(async move {
            let mut signals = Some((started, wait_for_release));
            old_cache
                .provider_info_with(
                    Provider::Antigravity,
                    ProviderRefresh::Refresh,
                    ttl,
                    find_path,
                    |provider, path| {
                        let (started, wait_for_release) = signals.take().unwrap();
                        async move {
                            started.send(()).unwrap();
                            wait_for_release.await.unwrap();
                            CliProbe::Ready(make_cli_info(
                                provider,
                                path.as_deref(),
                                Some("1.0"),
                                Some(false),
                                None,
                            ))
                        }
                    },
                    |_| async { None },
                )
                .await
        });
        wait_for_start.await.unwrap();

        let fresh = tokio::time::timeout(
            Duration::from_secs(5),
            cache.provider_info_with(
                Provider::Antigravity,
                ProviderRefresh::Supersede,
                ttl,
                find_path,
                |provider, path| async move {
                    CliProbe::Ready(make_cli_info(
                        provider,
                        path.as_deref(),
                        Some("1.0"),
                        Some(true),
                        None,
                    ))
                },
                |_| async { None },
            ),
        )
        .await
        .expect("post-login request waited on the old probe");
        assert_eq!(fresh.logged_in, Some(true));

        release.send(()).unwrap();
        assert_eq!(old.await.unwrap().logged_in, Some(false));
        let cached = cache
            .provider_info_with(
                Provider::Antigravity,
                ProviderRefresh::Cached,
                ttl,
                find_path,
                |_, _| async { panic!("expected the post-login cache entry") },
                |_| async { None },
            )
            .await;
        assert_eq!(cached.logged_in, Some(true));
    }

    #[tokio::test]
    async fn different_providers_probe_in_parallel_without_blocking_each_other() {
        use crate::agents::{CliProbe, Provider};

        let cache = Arc::new(ProviderCache::new());
        // Barrier(2): can only be crossed if Claude and Antigravity run simultaneously.
        let barrier = Arc::new(tokio::sync::Barrier::new(2));
        let ttl = std::time::Duration::from_secs(60);

        let run = |p: Provider| {
            let cache = Arc::clone(&cache);
            let barrier = Arc::clone(&barrier);
            async move {
                cache
                    .provider_info_with(
                        p,
                        ProviderRefresh::Cached,
                        ttl,
                        |prov| match prov {
                            Provider::Claude => Some("/bin/claude".into()),
                            Provider::Antigravity | Provider::Codex => Some("/bin/agy".into()),
                        },
                        move |prov, path| {
                            let barrier = Arc::clone(&barrier);
                            async move {
                                barrier.wait().await;
                                CliProbe::Ready(make_cli_info(
                                    prov,
                                    path.as_deref(),
                                    Some("ok"),
                                    None,
                                    None,
                                ))
                            }
                        },
                        |_| async { None },
                    )
                    .await
            }
        };

        let (c, a) = tokio::time::timeout(std::time::Duration::from_secs(2), async {
            tokio::join!(run(Provider::Claude), run(Provider::Antigravity))
        })
        .await
        .expect("Claude and Antigravity should be probed concurrently without blocking each other");
        assert_eq!(c.version.as_deref(), Some("ok"));
        assert_eq!(a.version.as_deref(), Some("ok"));
    }

    #[tokio::test]
    async fn path_change_during_in_flight_does_not_return_stale_path_result() {
        use crate::agents::{CliProbe, Provider};

        let cache = Arc::new(ProviderCache::new());
        let entered_a = Arc::new(tokio::sync::Notify::new());
        let release_a = Arc::new(tokio::sync::Notify::new());
        let ttl = std::time::Duration::from_secs(60);

        let cache_a = Arc::clone(&cache);
        let entered_a_clone = Arc::clone(&entered_a);
        let release_a_clone = Arc::clone(&release_a);
        let req_a = tokio::spawn(async move {
            cache_a
                .provider_info_with(
                    Provider::Claude,
                    ProviderRefresh::Cached,
                    ttl,
                    |_| Some("/a/claude".into()),
                    move |prov, path| {
                        let entered_a = Arc::clone(&entered_a_clone);
                        let release_a = Arc::clone(&release_a_clone);
                        async move {
                            entered_a.notify_one();
                            release_a.notified().await;
                            CliProbe::Ready(make_cli_info(
                                prov,
                                path.as_deref(),
                                Some("1.0-a"),
                                None,
                                None,
                            ))
                        }
                    },
                    |_| async { None },
                )
                .await
        });

        entered_a.notified().await;

        // While `/a/claude` is running, another request comes to `/b/claude`.
        let res_b = cache
            .provider_info_with(
                Provider::Claude,
                ProviderRefresh::Cached,
                ttl,
                |_| Some("/b/claude".into()),
                |prov, path| async move {
                    CliProbe::Ready(make_cli_info(
                        prov,
                        path.as_deref(),
                        Some("2.0-b"),
                        None,
                        None,
                    ))
                },
                |_| async { None },
            )
            .await;
        assert_eq!(res_b.path.as_deref(), Some("/b/claude"));
        assert_eq!(res_b.version.as_deref(), Some("2.0-b"));

        // Release of `/a/claude` completed late: no overwriting of `/b/claude`'s cache.
        release_a.notify_one();
        let res_a = req_a.await.unwrap();
        assert_eq!(res_a.path.as_deref(), Some("/a/claude"));
        assert_eq!(res_a.version.as_deref(), Some("1.0-a"));

        let res_b_cached = cache
            .provider_info_with(
                Provider::Claude,
                ProviderRefresh::Cached,
                ttl,
                |_| Some("/b/claude".into()),
                |_, _| async { panic!("/b/claude should not be probed again while it is cached") },
                |_| async { None },
            )
            .await;
        assert_eq!(res_b_cached.version.as_deref(), Some("2.0-b"));
    }

    #[tokio::test]
    async fn cleans_in_flight_on_probe_panic_and_request_cancellation() {
        use crate::agents::{CliProbe, Provider};

        let cache = Arc::new(ProviderCache::new());
        let ttl = std::time::Duration::from_secs(60);

        // Task probe panicked -> `in_flight` must be cleared for next request.
        let cache_panic = Arc::clone(&cache);
        let panicked = tokio::spawn(async move {
            cache_panic
                .provider_info_with(
                    Provider::Claude,
                    ProviderRefresh::Cached,
                    ttl,
                    |_| Some("/bin/claude".into()),
                    |_, _| async { panic!("unexpected probe failure") },
                    |_| async { None },
                )
                .await
        })
        .await;
        assert!(panicked.is_err());

        let after_panic = tokio::time::timeout(
            std::time::Duration::from_secs(2),
            cache.provider_info_with(
                Provider::Claude,
                ProviderRefresh::Cached,
                ttl,
                |_| Some("/bin/claude".into()),
                |prov, path| async move {
                    CliProbe::Ready(make_cli_info(
                        prov,
                        path.as_deref(),
                        Some("recovered"),
                        None,
                        None,
                    ))
                },
                |_| async { None },
            ),
        )
        .await
        .expect("request must complete after the earlier probe panics");
        assert_eq!(after_panic.version.as_deref(), Some("recovered"));

        // The single request was canceled in between -> task probe in `tokio::spawn` still completed and cleared `in_flight`.
        let entered = Arc::new(tokio::sync::Notify::new());
        let release = Arc::new(tokio::sync::Notify::new());
        let cache_abort = Arc::clone(&cache);
        let entered_clone = Arc::clone(&entered);
        let release_clone = Arc::clone(&release);
        let aborted_handle = tokio::spawn(async move {
            cache_abort
                .provider_info_with(
                    Provider::Antigravity,
                    ProviderRefresh::Cached,
                    ttl,
                    |_| Some("/bin/agy".into()),
                    move |prov, path| {
                        let entered = Arc::clone(&entered_clone);
                        let release = Arc::clone(&release_clone);
                        async move {
                            entered.notify_one();
                            release.notified().await;
                            CliProbe::Ready(make_cli_info(
                                prov,
                                path.as_deref(),
                                Some("1.5.0"),
                                None,
                                None,
                            ))
                        }
                    },
                    |_| async { None },
                )
                .await
        });
        entered.notified().await;
        aborted_handle.abort();
        let _ = aborted_handle.await;
        release.notify_one();

        let after_abort = tokio::time::timeout(
            std::time::Duration::from_secs(2),
            cache.provider_info_with(
                Provider::Antigravity,
                ProviderRefresh::Cached,
                ttl,
                |_| Some("/bin/agy".into()),
                |prov, path| async move {
                    CliProbe::Ready(make_cli_info(
                        prov,
                        path.as_deref(),
                        Some("fallback"),
                        None,
                        None,
                    ))
                },
                |_| async { None },
            ),
        )
        .await
        .expect("request must complete after cancelling the previous caller");
        assert_eq!(after_abort.version.as_deref(), Some("1.5.0"));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn providers_http_route_switches_cli_paths_and_supports_refresh() {
        let dir = tempfile::tempdir().unwrap();
        #[cfg(windows)]
        let (claude_a, claude_b, agy) = {
            let ca = dir.path().join("claude-a.cmd");
            std::fs::write(
                &ca,
                "@echo off\r\nif \"%1\"==\"--version\" (\r\n  echo 1.0.0-a\r\n  exit /b 0\r\n)\r\nif \"%1\"==\"auth\" (\r\n  echo {\"loggedIn\":true,\"loginExpiresAt\":\"2030-01-01T00:00:00Z\"}\r\n  exit /b 0\r\n)\r\nexit /b 1\r\n",
            )
            .unwrap();
            let cb = dir.path().join("claude-b.cmd");
            std::fs::write(
                &cb,
                "@echo off\r\nif \"%1\"==\"--version\" (\r\n  echo 2.0.0-b\r\n  exit /b 0\r\n)\r\nif \"%1\"==\"auth\" (\r\n  echo {\"loggedIn\":false}\r\n  exit /b 0\r\n)\r\nexit /b 1\r\n",
            )
            .unwrap();
            let ag = dir.path().join("agy.cmd");
            std::fs::write(
                &ag,
                "@echo off\r\nif \"%1\"==\"--version\" (\r\n  echo 0.9.0\r\n  exit /b 0\r\n)\r\nif \"%1\"==\"models\" (\r\n  echo gemini-2.5-pro\r\n  exit /b 0\r\n)\r\nexit /b 1\r\n",
            )
            .unwrap();
            (ca, cb, ag)
        };
        #[cfg(unix)]
        let (claude_a, claude_b, agy) = {
            use std::os::unix::fs::PermissionsExt;
            let write_sh = |name: &str, body: &str| {
                let p = dir.path().join(name);
                std::fs::write(&p, format!("#!/bin/sh\n{body}\n")).unwrap();
                std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
                p
            };
            let ca = write_sh(
                "claude-a.sh",
                "if [ \"$1\" = \"--version\" ]; then echo 1.0.0-a; exit 0; fi\nif [ \"$1\" = \"auth\" ]; then echo '{\"loggedIn\":true,\"loginExpiresAt\":\"2030-01-01T00:00:00Z\"}'; exit 0; fi\nexit 1",
            );
            let cb = write_sh(
                "claude-b.sh",
                "if [ \"$1\" = \"--version\" ]; then echo 2.0.0-b; exit 0; fi\nif [ \"$1\" = \"auth\" ]; then echo '{\"loggedIn\":false}'; exit 0; fi\nexit 1",
            );
            let ag = write_sh(
                "agy.sh",
                "if [ \"$1\" = \"--version\" ]; then echo 0.9.0; exit 0; fi\nif [ \"$1\" = \"models\" ]; then echo gemini-2.5-pro; exit 0; fi\nexit 1",
            );
            (ca, cb, ag)
        };

        let claude_path = Arc::new(Mutex::new(claude_a));
        let resolver_path = Arc::clone(&claude_path);
        let cache = Arc::new(ProviderCache::with_cli_resolver(
            move |provider| match provider {
                Provider::Claude => Some(resolver_path.lock().unwrap().clone()),
                Provider::Antigravity => Some(agy.clone()),
                Provider::Codex => None,
            },
        ));

        let hub = Arc::new(Hub::new(
            crate::db::open_in_memory().unwrap(),
            "http://127.0.0.1:7777",
        ));
        let router = router_with_provider_cache(hub, cache);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });

        let first: serde_json::Value = tokio::task::spawn_blocking(move || {
            ureq::get(&format!("http://{addr}/providers"))
                .call()
                .unwrap()
                .body_mut()
                .read_json()
                .unwrap()
        })
        .await
        .unwrap();
        let arr = first.as_array().unwrap();
        assert_eq!(arr.len(), 3);
        assert_eq!(arr[0]["provider"], "claude");
        assert_eq!(arr[0]["version"], "1.0.0-a");
        assert_eq!(arr[0]["logged_in"], true);
        assert_eq!(arr[1]["provider"], "antigravity");
        assert_eq!(arr[1]["version"], "0.9.0");
        assert_eq!(arr[1]["models"], json!(["gemini-2.5-pro"]));
        assert_eq!(arr[1]["logged_in"], true);

        *claude_path.lock().unwrap() = claude_b;
        let second: serde_json::Value = tokio::task::spawn_blocking(move || {
            ureq::get(&format!("http://{addr}/providers"))
                .call()
                .unwrap()
                .body_mut()
                .read_json()
                .unwrap()
        })
        .await
        .unwrap();
        assert_eq!(second[0]["version"], "2.0.0-b");
        assert_eq!(second[0]["logged_in"], false);
        assert_eq!(second[1]["version"], "0.9.0");

        let refreshed: serde_json::Value = tokio::task::spawn_blocking(move || {
            ureq::get(&format!("http://{addr}/providers?refresh=1"))
                .call()
                .unwrap()
                .body_mut()
                .read_json()
                .unwrap()
        })
        .await
        .unwrap();
        assert_eq!(refreshed[0]["version"], "2.0.0-b");
        assert_eq!(refreshed[1]["version"], "0.9.0");

        // POST /providers/{provider}/refresh: just probe back to the right provider.
        let (ok_status, ok_body, bad_status) = tokio::task::spawn_blocking(move || {
            let client: ureq::Agent = ureq::Agent::config_builder()
                .http_status_as_error(false)
                .build()
                .into();
            let mut ok = client
                .post(&format!("http://{addr}/providers/antigravity/refresh"))
                .send_json(json!({}))
                .unwrap();
            let ok_status = ok.status().as_u16();
            let ok_body: serde_json::Value = ok.body_mut().read_json().unwrap();
            let bad = client
                .post(&format!("http://{addr}/providers/nope/refresh"))
                .send_json(json!({}))
                .unwrap();
            (ok_status, ok_body, bad.status().as_u16())
        })
        .await
        .unwrap();
        assert_eq!(ok_status, 200);
        assert_eq!(ok_body["provider"], "antigravity");
        assert_eq!(ok_body["version"], "0.9.0");
        assert!(
            (400..500).contains(&bad_status),
            "Unknown provider should return 4xx, got {bad_status}"
        );
        server.abort();
        assert!(server.await.unwrap_err().is_cancelled());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn labels_and_room_defaults_api() {
        let proj = tempfile::tempdir().unwrap();
        let folder = proj.path().to_str().unwrap().to_string();
        let hub = Arc::new(Hub::new(
            crate::db::open_in_memory().unwrap(),
            "http://127.0.0.1:7777",
        ));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let router_hub = Arc::clone(&hub);
        tokio::spawn(async move { axum::serve(listener, router(router_hub)).await.unwrap() });

        tokio::task::spawn_blocking(move || {
            let client: ureq::Agent = ureq::Agent::config_builder()
                .http_status_as_error(false)
                .build()
                .into();
            let get = |path: &str| -> (u16, serde_json::Value) {
                let mut r = client.get(&format!("http://{addr}{path}")).call().unwrap();
                let status = r.status().as_u16();
                let body = r.body_mut().read_json().unwrap();
                (status, body)
            };
            let post = |path: &str, payload: serde_json::Value| -> (u16, serde_json::Value) {
                let mut r = client
                    .post(&format!("http://{addr}{path}"))
                    .send_json(payload)
                    .unwrap();
                let status = r.status().as_u16();
                let body = r.body_mut().read_json().unwrap();
                (status, body)
            };

            // 1. GET /labels
            let (st, labels) = get("/labels");
            assert_eq!(st, 200);
            let list = labels.as_array().unwrap();
            assert_eq!(list.len(), 6);
            let label_id = |name: &str| -> i64 {
                list.iter().find(|l| l["name"] == name).unwrap()["id"]
                    .as_i64()
                    .unwrap()
            };
            let planning_id = label_id("Planning");
            let code_id = label_id("Code");
            let design_id = label_id("Design");
            let design_review_id = label_id("Design review");
            assert!(list.iter().find(|l| l["id"] == code_id).unwrap()["writes_code"] == true);

            // 2. POST /labels (create new + match name returned with the same id)
            let (st, created) = post("/labels", json!({ "name": "  QA Automation  " }));
            assert_eq!(st, 200);
            assert_eq!(created["name"], "QA Automation");
            assert_eq!(created["builtin"], false);
            assert_eq!(created["writes_code"], false);
            let custom_id = created["id"].as_i64().unwrap();

            let (st, dup) = post("/labels", json!({ "name": "qaautomation" }));
            assert_eq!(st, 200);
            assert_eq!(dup["id"].as_i64().unwrap(), custom_id);

            let (st, bad_label) = post("/labels", json!({ "name": "   " }));
            assert_eq!(st, 400);
            assert!(bad_label["error"].as_str().is_some());

            // 3. GET /room-defaults before there is room
            let (st, d0) = get("/room-defaults");
            assert_eq!(st, 200);
            assert!(d0["from_room"].is_null());
            assert_eq!(d0["providers"][0]["provider"], "claude");
            assert_eq!(d0["providers"][0]["enabled"], true);
            assert_eq!(d0["providers"][0]["master"], true);
            assert_eq!(
                d0["providers"][0]["label_ids"],
                json!([planning_id, code_id])
            );
            assert_eq!(d0["providers"][1]["provider"], "antigravity");
            assert_eq!(d0["providers"][1]["enabled"], true);
            assert_eq!(d0["providers"][1]["master"], false);
            assert_eq!(
                d0["providers"][1]["label_ids"],
                json!([design_id, design_review_id])
            );

            // 4. POST/rooms with faulty providers must roll back completely (0 rooms)
            let (st, err_missing_folder) = post(
                "/rooms",
                json!({
                    "providers": [{ "provider": "claude", "master": true, "label_ids": [code_id] }]
                }),
            );
            assert_eq!(st, 400);
            assert!(
                err_missing_folder["error"]
                    .as_str()
                    .unwrap()
                    .contains("folder")
            );

            let (st, err_blank_folder) = post(
                "/rooms",
                json!({
                    "folder": "   ",
                    "providers": [{ "provider": "claude", "master": true, "label_ids": [code_id] }]
                }),
            );
            assert_eq!(st, 400);
            assert!(
                err_blank_folder["error"]
                    .as_str()
                    .unwrap()
                    .contains("folder")
            );

            let (st, _) = post(
                "/rooms",
                json!({
                    "folder": folder,
                    "providers": [{ "provider": "claude", "master": true, "label_ids": [999_999] }]
                }),
            );
            assert_eq!(st, 400);
            let (st, rooms_empty) = get("/rooms");
            assert_eq!(st, 200);
            assert_eq!(rooms_empty.as_array().unwrap().len(), 0);
            {
                let conn = hub.conn();
                let r_cnt: i64 = conn
                    .query_row("SELECT count(*) FROM rooms", [], |r| r.get(0))
                    .unwrap();
                let p_cnt: i64 = conn
                    .query_row("SELECT count(*) FROM projects", [], |r| r.get(0))
                    .unwrap();
                assert_eq!((r_cnt, p_cnt), (0, 0));
            }

            // Create a room with a label, rename it through the headline, close it -> GET/room-defaults from that room
            let (st, r1) = post(
                "/rooms",
                json!({
                    "folder": folder,
                    "providers": [{
                        "provider": "claude",
                        "master": true,
                        "label_ids": [planning_id, code_id],
                        "model": "opus",
                        "effort": "high"
                    }]
                }),
            );
            assert_eq!(st, 200);
            assert_eq!(r1["flow"], "labels");
            assert_eq!(r1["name"], "New room");
            let r1_code = r1["code"].as_str().unwrap().to_string();
            let r1_id = r1["id"].as_i64().unwrap();

            let (st, _) = post(
                &format!("/rooms/{r1_code}/messages"),
                json!({ "text": "Build a new checkout flow" }),
            );
            assert_eq!(st, 200);

            {
                let conn = hub.conn();
                conn.execute("UPDATE rooms SET status = 'closed' WHERE id = ?1", [r1_id])
                    .unwrap();
            }

            let (st, d1) = get("/room-defaults");
            assert_eq!(st, 200);
            assert_eq!(d1["from_room"]["name"], "Build a new checkout flow");
            assert_eq!(d1["providers"][0]["provider"], "claude");
            assert_eq!(d1["providers"][0]["enabled"], true);
            assert_eq!(d1["providers"][0]["master"], true);
            assert_eq!(
                d1["providers"][0]["label_ids"],
                json!([planning_id, code_id])
            );
            assert_eq!(d1["providers"][0]["model"], "opus");
            assert_eq!(d1["providers"][0]["effort"], "high");
            assert_eq!(d1["providers"][1]["provider"], "antigravity");
            assert_eq!(d1["providers"][1]["enabled"], false);
            assert_eq!(d1["providers"][1]["master"], false);
            assert_eq!(d1["providers"][1]["label_ids"], json!([]));

            // Create a new room to test agents, members, labels, masters.
            let (st, r2) = post(
                "/rooms",
                json!({
                    "folder": folder,
                    "providers": [{
                        "provider": "claude",
                        "master": true,
                        "label_ids": [planning_id],
                        "model": "sonnet",
                        "effort": "medium"
                    }]
                }),
            );
            assert_eq!(st, 200);
            let code2 = r2["code"].as_str().unwrap().to_string();

            let (st, detail) = get(&format!("/rooms/{code2}"));
            assert_eq!(st, 200);
            let claude_id = detail["members"][0]["id"].as_i64().unwrap();
            assert_eq!(detail["members"][0]["master"], true);

            // Added anti-gravity -> 200; added particle -> 400
            let (st, launched) = post(
                &format!("/rooms/{code2}/agents"),
                json!({ "provider": "antigravity", "label_ids": [design_id] }),
            );
            assert_eq!(st, 200);
            let agy_id = launched["id"].as_i64().unwrap();

            let (st, _) = post(
                &format!("/rooms/{code2}/agents"),
                json!({ "provider": "antigravity", "label_ids": [design_id] }),
            );
            assert_eq!(st, 400);

            let (st, _) = post(
                &format!("/rooms/{code2}/agents"),
                json!({ "provider": "claude" }),
            );
            assert_eq!(st, 400);

            // Creating a normal role room is still compatible with POST /rooms and POST /rooms/{code}/agents
            let (st, r_roles) = post(
                "/rooms",
                json!({ "name": "Role-based room", "goal": "test", "folder": folder }),
            );
            assert_eq!(st, 200);
            assert_eq!(r_roles["flow"], "roles");
            let roles_code = r_roles["code"].as_str().unwrap().to_string();
            let (st, _) = post(
                &format!("/rooms/{roles_code}/agents"),
                json!({ "provider": "claude", "role": "Coder" }),
            );
            assert_eq!(st, 200);

            // 7. POST /members/{id}/labels: empty model/effort remains; null is deleted
            let (st, _) = post(
                &format!("/members/{claude_id}/labels"),
                json!({ "label_ids": [planning_id, code_id] }),
            );
            assert_eq!(st, 200);
            let (st, detail) = get(&format!("/rooms/{code2}"));
            assert_eq!(st, 200);
            let claude_m = detail["members"]
                .as_array()
                .unwrap()
                .iter()
                .find(|m| m["id"] == claude_id)
                .unwrap();
            assert_eq!(claude_m["model"], "sonnet");
            assert_eq!(claude_m["effort"], "medium");
            assert_eq!(claude_m["writer"], true);
            assert_eq!(claude_m["labels"].as_array().unwrap().len(), 2);

            // Remove the model (null), change the effort ("high")
            let (st, _) = post(
                &format!("/members/{claude_id}/labels"),
                json!({ "label_ids": [code_id], "model": null, "effort": "high" }),
            );
            assert_eq!(st, 200);
            let (st, detail) = get(&format!("/rooms/{code2}"));
            assert_eq!(st, 200);
            let claude_m = detail["members"]
                .as_array()
                .unwrap()
                .iter()
                .find(|m| m["id"] == claude_id)
                .unwrap();
            assert!(claude_m["model"].is_null());
            assert_eq!(claude_m["effort"], "high");

            // Remove effort (null), empty model (still null), clear the label
            let (st, _) = post(
                &format!("/members/{claude_id}/labels"),
                json!({ "label_ids": [], "effort": null }),
            );
            assert_eq!(st, 200);
            let (st, detail) = get(&format!("/rooms/{code2}"));
            assert_eq!(st, 200);
            let claude_m = detail["members"]
                .as_array()
                .unwrap()
                .iter()
                .find(|m| m["id"] == claude_id)
                .unwrap();
            assert!(claude_m["model"].is_null());
            assert!(claude_m["effort"].is_null());
            assert_eq!(claude_m["writer"], false);
            assert_eq!(claude_m["labels"].as_array().unwrap().len(), 0);

            // 8. POST /rooms/{code}/master
            let (st, _) = post(
                &format!("/rooms/{code2}/master"),
                json!({ "member_id": agy_id }),
            );
            assert_eq!(st, 200);
            let (st, detail) = get(&format!("/rooms/{code2}"));
            assert_eq!(st, 200);
            let members = detail["members"].as_array().unwrap();
            assert_eq!(
                members.iter().find(|m| m["id"] == claude_id).unwrap()["master"],
                false
            );
            assert_eq!(
                members.iter().find(|m| m["id"] == agy_id).unwrap()["master"],
                true
            );

            let (st, _) = post(
                &format!("/rooms/{code2}/master"),
                json!({ "member_id": 999_999 }),
            );
            assert_eq!(st, 400);
        })
        .await
        .unwrap();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn room_tasks_and_task_actions_api() {
        use crate::tasks::TaskSpec;

        let proj = tempfile::tempdir().unwrap();
        let folder = proj.path().to_str().unwrap().to_string();
        let hub = Arc::new(Hub::new(
            crate::db::open_in_memory().unwrap(),
            "http://127.0.0.1:7777",
        ));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let router_hub = Arc::clone(&hub);
        tokio::spawn(async move { axum::serve(listener, router(router_hub)).await.unwrap() });

        tokio::task::spawn_blocking(move || {
            let client: ureq::Agent = ureq::Agent::config_builder()
                .http_status_as_error(false)
                .build()
                .into();
            let get = |path: &str| -> (u16, serde_json::Value) {
                let mut r = client.get(&format!("http://{addr}{path}")).call().unwrap();
                let status = r.status().as_u16();
                let body = r.body_mut().read_json().unwrap();
                (status, body)
            };
            let post = |path: &str, payload: serde_json::Value| -> (u16, serde_json::Value) {
                let mut r = client
                    .post(&format!("http://{addr}{path}"))
                    .send_json(payload)
                    .unwrap();
                let status = r.status().as_u16();
                let body = r.body_mut().read_json().unwrap();
                (status, body)
            };

            let (st, labels) = get("/labels");
            assert_eq!(st, 200);
            let label_id = |name: &str| -> i64 {
                labels
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|l| l["name"] == name)
                    .unwrap()["id"]
                    .as_i64()
                    .unwrap()
            };
            let planning_id = label_id("Planning");
            let code_id = label_id("Code");
            let design_id = label_id("Design");

            let (st, room) = post(
                "/rooms",
                json!({
                    "folder": folder,
                    "providers": [
                        { "provider": "claude", "master": true, "label_ids": [planning_id, code_id] },
                        { "provider": "antigravity", "master": false, "label_ids": [design_id] }
                    ]
                }),
            );
            assert_eq!(st, 200);
            let code = room["code"].as_str().unwrap().to_string();

            let (st, empty_tasks) = get(&format!("/rooms/{code}/tasks"));
            assert_eq!(st, 200);
            assert_eq!(empty_tasks, json!([]));
            let (st, _) = get("/rooms/nope/tasks");
            assert_eq!(st, 400);

            let (st, detail) = get(&format!("/rooms/{code}"));
            assert_eq!(st, 200);
            let members = detail["members"].as_array().unwrap();
            let claude_id = members
                .iter()
                .find(|m| m["label"] == "Claude")
                .unwrap()["id"]
                .as_i64()
                .unwrap();
            let agy_id = members
                .iter()
                .find(|m| m["label"] == "Antigravity")
                .unwrap()["id"]
                .as_i64()
                .unwrap();
            let key_of = |mid: i64| -> String {
                hub.conn()
                    .query_row("SELECT session_key FROM members WHERE id = ?1", [mid], |r| {
                        r.get(0)
                    })
                    .unwrap()
            };
            let ck = key_of(claude_id);
            let ak = key_of(agy_id);
            hub.read(&ck).unwrap();
            hub.read(&ak).unwrap();

            hub.post_user(&code, "Design and implement the new feature").unwrap();
            let m_turn = hub.turn_start(claude_id).unwrap();
            hub.begin_task_turn(claude_id, &m_turn).unwrap();
            hub.read(&ck).unwrap();
            hub.create_tasks(
                &ck,
                &[
                    TaskSpec {
                        ref_id: Some("d".into()),
                        label: "Design".into(),
                        provider: None,
                        title: "Design the UI".into(),
                        brief: Some("Design the screen".into()),
                        after: None,
                    },
                    TaskSpec {
                        ref_id: Some("c".into()),
                        label: "Code".into(),
                        provider: None,
                        title: "Implement the API".into(),
                        brief: None,
                        after: Some(vec!["d".into()]),
                    },
                    TaskSpec {
                        ref_id: Some("p".into()),
                        label: "Planning".into(),
                        provider: None,
                        title: "Summarize the work".into(),
                        brief: None,
                        after: Some(vec!["c".into()]),
                    },
                ],
            )
            .unwrap();
            let master_msg_id = hub
                .post_turn_reply(claude_id, &m_turn, "I created three tasks.")
                .unwrap()
                .unwrap();
            hub.settle_task_turn(
                claude_id,
                std::time::Instant::now(),
                false,
                &m_turn,
                Some(("I created three tasks.", None)),
                None,
            )
            .unwrap();

            let (st, plans) = get(&format!("/rooms/{code}/tasks"));
            assert_eq!(st, 200);
            let plans_arr = plans.as_array().unwrap();
            assert_eq!(plans_arr.len(), 1);
            assert_eq!(plans_arr[0]["message_id"], master_msg_id);
            let tasks = plans_arr[0]["tasks"].as_array().unwrap();
            assert_eq!(tasks.len(), 3);
            let t1_id = tasks[0]["id"].as_i64().unwrap();
            let t2_id = tasks[1]["id"].as_i64().unwrap();
            let t3_id = tasks[2]["id"].as_i64().unwrap();
            assert_eq!(tasks[0]["state"], "queued");
            assert_eq!(tasks[0]["provider"], "Antigravity");
            assert_eq!(tasks[0]["label"], "Design");
            assert_eq!(tasks[1]["state"], "waiting_dep");
            assert_eq!(tasks[1]["waiting_for"], "Design");
            assert_eq!(tasks[2]["state"], "waiting_dep");
            assert_eq!(tasks[2]["waiting_for"], "Code");

            // Antigravity runs Task #1, sending messages and requesting permission to join `reason`.
            let t1_turn = hub.turn_start(agy_id).unwrap();
            hub.begin_task_turn(agy_id, &t1_turn).unwrap();
            hub.read(&ak).unwrap();
            hub.post_agent(&ak, "WIP checking the changes", None).unwrap();
            hub.request_permission(&ak, "Bash", "npx stylelint .", Some("Check CSS"))
                .unwrap();

            let (st, perms) = get(&format!("/rooms/{code}/permissions"));
            assert_eq!(st, 200);
            let perms_arr = perms.as_array().unwrap();
            assert_eq!(perms_arr.len(), 1);
            assert_eq!(perms_arr[0]["reason"], "Check CSS");
            assert_eq!(perms_arr[0]["tool_name"], "Bash");
            assert_eq!(perms_arr[0]["status"], "pending");

            let (st, msgs) = get(&format!("/rooms/{code}/messages?after=0"));
            assert_eq!(st, 200);
            let msgs_arr = msgs.as_array().unwrap();
            let master_msg = msgs_arr.iter().find(|m| m["id"] == master_msg_id).unwrap();
            assert!(master_msg["task_id"].is_null());
            let wip_msg = msgs_arr
                .iter()
                .find(|m| m["body"] == "WIP checking the changes")
                .unwrap();
            assert_eq!(wip_msg["task_id"], t1_id);

            let (st, plans) = get(&format!("/rooms/{code}/tasks"));
            assert_eq!(st, 200);
            assert_eq!(plans[0]["tasks"][0]["state"], "needs_user");

            // Follow the #1 error -> failed, then test retry, done, cancel through POST /tasks/{id}.
            hub.settle_task_turn(
                agy_id,
                std::time::Instant::now(),
                false,
                &t1_turn,
                None,
                Some("disconnected"),
            )
            .unwrap();
            let (st, plans) = get(&format!("/rooms/{code}/tasks"));
            assert_eq!(st, 200);
            assert_eq!(plans[0]["tasks"][0]["state"], "failed");
            assert_eq!(plans[0]["tasks"][0]["note"], "disconnected");

            let (st, res) = post(&format!("/tasks/{t1_id}"), json!({ "action": "retry" }));
            assert_eq!(st, 200);
            assert_eq!(res, json!({ "ok": true }));
            let (st, plans) = get(&format!("/rooms/{code}/tasks"));
            assert_eq!(st, 200);
            assert_eq!(plans[0]["tasks"][0]["state"], "queued");
            assert!(plans[0]["tasks"][0]["note"].is_null());

            let (st, res) = post(&format!("/tasks/{t1_id}"), json!({ "action": "done" }));
            assert_eq!(st, 200);
            assert_eq!(res, json!({ "ok": true }));
            let (st, plans) = get(&format!("/rooms/{code}/tasks"));
            assert_eq!(st, 200);
            assert_eq!(plans[0]["tasks"][0]["state"], "done");
            assert_eq!(plans[0]["tasks"][1]["state"], "queued");
            assert!(plans[0]["tasks"][1]["waiting_for"].is_null());

            let (st, res) = post(&format!("/tasks/{t2_id}"), json!({ "action": "cancel" }));
            assert_eq!(st, 200);
            assert_eq!(res, json!({ "ok": true }));
            let (st, plans) = get(&format!("/rooms/{code}/tasks"));
            assert_eq!(st, 200);
            assert_eq!(plans[0]["tasks"][1]["id"], t2_id);
            assert_eq!(plans[0]["tasks"][1]["state"], "cancelled");
            assert_eq!(plans[0]["tasks"][2]["id"], t3_id);
            assert_eq!(plans[0]["tasks"][2]["state"], "cancelled");

            let (st, _) = post(&format!("/tasks/{t1_id}"), json!({ "action": "retry" }));
            assert_eq!(st, 400);
            let (st, _) = post(&format!("/tasks/{t1_id}"), json!({ "action": "invalid" }));
            assert_eq!(st, 400);
        })
        .await
        .unwrap();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn room_rename_and_delete_routes() {
        let hub = Arc::new(Hub::new(
            crate::db::open_in_memory().unwrap(),
            "http://127.0.0.1:7777",
        ));
        let code = hub.create_room("Old", "", None, "review").unwrap().code;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, router(hub)).await.unwrap() });

        tokio::task::spawn_blocking(move || {
            let client: ureq::Agent = ureq::Agent::config_builder()
                .http_status_as_error(false)
                .build()
                .into();
            let rename = |code: &str, name: &str| -> (u16, serde_json::Value) {
                let mut r = client
                    .post(&format!("http://{addr}/rooms/{code}/name"))
                    .send_json(json!({ "name": name }))
                    .unwrap();
                let status = r.status().as_u16();
                (status, r.body_mut().read_json().unwrap())
            };
            let delete = |code: &str| -> (u16, serde_json::Value) {
                let mut r = client
                    .delete(&format!("http://{addr}/rooms/{code}"))
                    .call()
                    .unwrap();
                let status = r.status().as_u16();
                (status, r.body_mut().read_json().unwrap())
            };

            let (st, room) = rename(&code, " New ");
            assert_eq!(
                (st, room["name"].as_str(), room["code"].as_str()),
                (200, Some("New"), Some(code.as_str()))
            );
            assert_eq!(rename(&code, "  ").0, 400);
            assert_eq!(rename("none", "Name").0, 404);
            assert_eq!(delete("none").0, 404);
            assert_eq!(delete(&code), (200, json!({ "ok": true })));
            assert_eq!(delete(&code).0, 404);
            assert_eq!(rename(&code, "Name").0, 404);
        })
        .await
        .unwrap();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn roles_members_and_agent_lifecycle_routes() {
        let proj = tempfile::tempdir().unwrap();
        let hub = Arc::new(Hub::new(
            crate::db::open_in_memory().unwrap(),
            "http://127.0.0.1:7777",
        ));
        let code = hub
            .create_room("Team", "", Some(proj.path().to_str().unwrap()), "review")
            .unwrap()
            .code;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, router(hub)).await.unwrap() });

        tokio::task::spawn_blocking(move || {
            let client: ureq::Agent = ureq::Agent::config_builder()
                .http_status_as_error(false)
                .build()
                .into();
            let get = |path: &str| -> (u16, serde_json::Value) {
                let mut r = client.get(&format!("http://{addr}{path}")).call().unwrap();
                let status = r.status().as_u16();
                (status, r.body_mut().read_json().unwrap())
            };
            let post = |path: &str, body: serde_json::Value| -> (u16, serde_json::Value) {
                let mut r = client
                    .post(&format!("http://{addr}{path}"))
                    .send_json(body)
                    .unwrap();
                let status = r.status().as_u16();
                (status, r.body_mut().read_json().unwrap())
            };

            let (st, created_role) = post(
                "/roles",
                json!({ "name": "QA", "instructions": "Verify regressions." }),
            );
            assert_eq!(st, 200);
            let role_id = created_role["id"].as_i64().unwrap();

            let (st, updated) = post(
                &format!("/roles/{role_id}"),
                json!({ "instructions": "Verify regressions thoroughly." }),
            );
            assert_eq!((st, updated), (200, json!({ "ok": true })));

            let (st, all_roles) = get("/roles");
            assert_eq!(st, 200);
            assert!(all_roles.as_array().unwrap().iter().any(
                |r| r["id"] == role_id && r["instructions"] == "Verify regressions thoroughly."
            ));

            let (st, library) = get("/roles/library");
            assert_eq!(st, 200);
            let lib_id = library.as_array().unwrap()[0]["id"]
                .as_str()
                .unwrap()
                .to_owned();
            let (st, added_lib) = post("/roles/library", json!({ "id": lib_id }));
            assert_eq!(st, 200);
            assert!(added_lib["id"].as_i64().is_some());

            let (st, launched) = post(
                &format!("/rooms/{code}/agents"),
                json!({ "provider": "claude", "role": "QA" }),
            );
            assert_eq!(st, 200);
            let member_id = launched["id"].as_i64().unwrap();

            assert_eq!(
                post(
                    &format!("/rooms/{code}/writer"),
                    json!({ "member_id": member_id })
                ),
                (200, json!({ "ok": true }))
            );
            assert_eq!(
                post(
                    &format!("/members/{member_id}/role"),
                    json!({ "role": "QA" })
                ),
                (200, json!({ "ok": true }))
            );
            assert_eq!(
                post(&format!("/members/{member_id}/restart"), json!({})),
                (200, json!({ "ok": true }))
            );
            assert_eq!(
                post(&format!("/members/{member_id}/resume"), json!({})),
                (200, json!({ "ok": true }))
            );
            assert_eq!(
                post(&format!("/members/{member_id}/remove"), json!({})),
                (200, json!({ "ok": true }))
            );
            assert_eq!(
                post(&format!("/members/{member_id}/resume"), json!({})).0,
                400
            );

            let (st, err) = post("/handoffs/99999", json!({ "approve": true }));
            assert_eq!(st, 400);
            assert!(err["error"].as_str().is_some());
        })
        .await
        .unwrap();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn canvas_files_and_env_routes() {
        let proj = tempfile::tempdir().unwrap();
        let board_dir = proj.path().join(".strix").join("canvas").join("home");
        std::fs::create_dir_all(&board_dir).unwrap();
        std::fs::write(board_dir.join("Hero.html"), "<h1>Hello</h1>").unwrap();

        let hub = Arc::new(Hub::new(
            crate::db::open_in_memory().unwrap(),
            "http://127.0.0.1:7777",
        ));
        let code = hub
            .create_room("Design", "", Some(proj.path().to_str().unwrap()), "review")
            .unwrap()
            .code;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, router(hub)).await.unwrap() });

        tokio::task::spawn_blocking(move || {
            let client: ureq::Agent = ureq::Agent::config_builder()
                .http_status_as_error(false)
                .build()
                .into();

            let mut list_resp = client
                .get(&format!("http://{addr}/rooms/{code}/canvas"))
                .call()
                .unwrap();
            assert_eq!(list_resp.status().as_u16(), 200);
            let canvas_json: serde_json::Value = list_resp.body_mut().read_json().unwrap();
            assert_eq!(canvas_json["pages"][0]["name"], "home");

            let mut board_resp = client
                .get(&format!("http://{addr}/rooms/{code}/canvas/home/Hero.html"))
                .call()
                .unwrap();
            assert_eq!(board_resp.status().as_u16(), 200);
            assert_eq!(
                board_resp
                    .headers()
                    .get("content-security-policy")
                    .and_then(|v| v.to_str().ok()),
                Some(SANDBOX_CSP)
            );
            assert_eq!(
                board_resp
                    .headers()
                    .get("cache-control")
                    .and_then(|v| v.to_str().ok()),
                Some("no-store")
            );
            assert!(
                board_resp
                    .body_mut()
                    .read_to_string()
                    .unwrap()
                    .contains("<h1>Hello</h1>")
            );

            let mut comment_resp = client
                .post(&format!("http://{addr}/rooms/{code}/canvas/comments"))
                .send_json(json!({
                    "page": "home",
                    "file": "Hero.html",
                    "selector": "h1",
                    "text": "Increase contrast"
                }))
                .unwrap();
            assert_eq!(comment_resp.status().as_u16(), 200);
            let comment_json: serde_json::Value = comment_resp.body_mut().read_json().unwrap();
            assert!(comment_json["id"].as_i64().is_some());

            let mut env_resp = client
                .get(&format!("http://{addr}/rooms/{code}/env"))
                .call()
                .unwrap();
            assert_eq!(env_resp.status().as_u16(), 200);
            let env_json: serde_json::Value = env_resp.body_mut().read_json().unwrap();
            assert!(env_json.is_object());

            let pr_resp = client
                .post(&format!("http://{addr}/rooms/{code}/prs"))
                .send_json(json!({ "pr": "not-a-pr" }))
                .unwrap();
            assert_eq!(pr_resp.status().as_u16(), 400);

            let mut upload_resp = client
                .post(&format!("http://{addr}/rooms/{code}/files"))
                .send_json(json!({
                    "name": "note.txt",
                    "mime": "text/plain",
                    "data_base64": "aGVsbG8="
                }))
                .unwrap();
            assert_eq!(upload_resp.status().as_u16(), 200);
            let uploaded: serde_json::Value = upload_resp.body_mut().read_json().unwrap();
            let file_id = uploaded["id"].as_i64().unwrap();

            let mut files_resp = client
                .get(&format!("http://{addr}/rooms/{code}/files"))
                .call()
                .unwrap();
            assert_eq!(files_resp.status().as_u16(), 200);
            let files_json: serde_json::Value = files_resp.body_mut().read_json().unwrap();
            assert_eq!(files_json.as_array().unwrap().len(), 1);

            let mut del_resp = client
                .delete(&format!("http://{addr}/rooms/{code}/files/{file_id}"))
                .call()
                .unwrap();
            assert_eq!(del_resp.status().as_u16(), 200);
            assert_eq!(
                del_resp
                    .body_mut()
                    .read_json::<serde_json::Value>()
                    .unwrap(),
                json!({ "ok": true })
            );
        })
        .await
        .unwrap();
    }
}
