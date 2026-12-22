use std::sync::Arc;

use axum::{
    Json,
    extract::{Path, Query, State},
};
use serde::Deserialize;
use serde_json::json;

use super::{ApiError, ApiResult};
use crate::{hub::Hub, permissions::RoomPermissionMode};

#[derive(Deserialize)]
pub(super) struct NewRoom {
    folder: Option<String>,
    #[serde(default)]
    providers: Vec<crate::hub::NewRoomProvider>,
}

pub(super) async fn create_room(State(h): State<Arc<Hub>>, Json(r): Json<NewRoom>) -> ApiResult {
    let folder = r.folder.as_deref().map(str::trim).unwrap_or_default();
    Ok(Json(json!(h.create_labels_room(folder, &r.providers)?)))
}

pub(super) async fn room_usage(State(h): State<Arc<Hub>>, Path(code): Path<String>) -> ApiResult {
    Ok(Json(json!(h.room_usage(&code)?)))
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
    Ok(Json(json!({
        "room": room,
        "base_permission_mode": base_permission_mode,
        "full_access_session": access.active,
        "full_access_eligible_member_ids": access.eligible_member_ids,
        "permission_mode_limits": Hub::permission_mode_messages(&members, RoomPermissionMode::unsupported_reason)
            .into_iter().collect::<std::collections::HashMap<_, _>>(),
        "members": members,
        "queued": h.queued_requests(&code)?,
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
                return Err(ApiError::bad_request("Confirm Full access for this room"));
            }
            if !headers
                .get("x-strix-owner")
                .and_then(|value| value.to_str().ok())
                .is_some_and(|key| h.is_owner_key(key))
            {
                return Err(ApiError::bad_request(
                    "Full access can only be enabled from the Strix desktop app running this Hub",
                ));
            }
            h.grant_full_access(&code)?;
        }
        RoomPermissionMode::Manual | RoomPermissionMode::AcceptEdits => {
            return Err(ApiError::bad_request("Choose Auto or Full access"));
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
