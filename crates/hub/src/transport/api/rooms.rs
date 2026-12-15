use std::sync::Arc;

use axum::{
    Json,
    extract::{Path, Query, State},
};
use serde::Deserialize;
use serde_json::json;

use super::ApiResult;
use crate::{agents::Provider, hub::Hub, permissions::RoomPermissionMode};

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

pub(super) async fn create_room(
    State(h): State<Arc<Hub>>,
    Json(v): Json<serde_json::Value>,
) -> ApiResult {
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

pub(super) async fn list_rooms(State(h): State<Arc<Hub>>) -> ApiResult {
    Ok(Json(json!(h.list_rooms()?)))
}

pub(super) async fn room(State(h): State<Arc<Hub>>, Path(code): Path<String>) -> ApiResult {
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
pub(super) struct RenameRoom {
    name: String,
}

pub(super) async fn rename_room(
    State(h): State<Arc<Hub>>,
    Path(code): Path<String>,
    Json(request): Json<RenameRoom>,
) -> ApiResult {
    Ok(Json(json!(h.rename_room(&code, &request.name)?)))
}

pub(super) async fn delete_room(State(h): State<Arc<Hub>>, Path(code): Path<String>) -> ApiResult {
    // Its own task: a client that disconnects must not skip the cleanup after the commit.
    tokio::spawn(async move { h.delete_room(&code).await }).await??;
    Ok(Json(json!({"ok": true})))
}

#[derive(Deserialize)]
pub(super) struct SetPermissionMode {
    permission_mode: RoomPermissionMode,
    #[serde(default)]
    confirm_full_access: bool,
}

pub(super) async fn set_permission_mode(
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

pub(super) async fn clear_full_access(
    State(h): State<Arc<Hub>>,
    Path(code): Path<String>,
) -> ApiResult {
    let mode = h.clear_full_access(&code)?;
    Ok(Json(json!({"permission_mode": mode})))
}

#[derive(Deserialize)]
pub(super) struct After {
    #[serde(default)]
    after: i64,
}

pub(super) async fn messages(
    State(h): State<Arc<Hub>>,
    Path(code): Path<String>,
    Query(a): Query<After>,
) -> ApiResult {
    Ok(Json(json!(h.messages(&code, a.after)?)))
}

#[derive(Deserialize)]
pub(super) struct Say {
    #[serde(default)]
    text: String,
    #[serde(default)]
    attachment_ids: Vec<i64>,
}

/// User's message board: post messages to the room (file attached if available).
pub(super) async fn say(
    State(h): State<Arc<Hub>>,
    Path(code): Path<String>,
    Json(s): Json<Say>,
) -> ApiResult {
    let id = h.post_user_with_attachments(&code, &s.text, &s.attachment_ids)?;
    Ok(Json(json!({"id": id})))
}

#[derive(Deserialize)]
pub(super) struct Writer {
    /// null = everyone is filed
    member_id: Option<i64>,
}

pub(super) async fn set_writer(
    State(h): State<Arc<Hub>>,
    Path(code): Path<String>,
    Json(w): Json<Writer>,
) -> ApiResult {
    h.set_writer(&code, w.member_id)?;
    Ok(Json(json!({"ok": true})))
}

#[derive(Deserialize)]
pub(super) struct Pin {
    pinned: bool,
}

pub(super) async fn set_pinned(
    State(h): State<Arc<Hub>>,
    Path(code): Path<String>,
    Json(p): Json<Pin>,
) -> ApiResult {
    h.set_pinned(&code, p.pinned)?;
    Ok(Json(json!({"ok": true})))
}

pub(super) async fn env(State(h): State<Arc<Hub>>, Path(code): Path<String>) -> ApiResult {
    Ok(Json(h.environment(&code)?))
}

/// Re-read git and PR right now.
pub(super) async fn refresh_env(State(h): State<Arc<Hub>>, Path(code): Path<String>) -> ApiResult {
    let warning = crate::watch::refresh_room(&h, &crate::watch::Tools::find(), &code).await?;
    let mut env = h.environment(&code)?;
    env["warning"] = json!(warning);
    Ok(Json(env))
}

#[derive(Deserialize)]
pub(super) struct LinkPr {
    /// PR number or GitHub PR link
    pr: String,
}

pub(super) async fn link_pr(
    State(h): State<Arc<Hub>>,
    Path(code): Path<String>,
    Json(l): Json<LinkPr>,
) -> ApiResult {
    Ok(Json(json!({"linked": h.link_pr_user(&code, &l.pr)?})))
}

pub(super) async fn room_defaults(State(h): State<Arc<Hub>>) -> ApiResult {
    Ok(Json(json!(h.room_defaults()?)))
}

#[derive(Deserialize)]
pub(super) struct SetMaster {
    member_id: i64,
}

pub(super) async fn set_master(
    State(h): State<Arc<Hub>>,
    Path(code): Path<String>,
    Json(body): Json<SetMaster>,
) -> ApiResult {
    h.set_master(&code, body.member_id)?;
    Ok(Json(json!({"ok": true})))
}
