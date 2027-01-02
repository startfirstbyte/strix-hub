use std::sync::Arc;

use axum::{
    Json,
    extract::{Path, Query, State},
};
use serde::Deserialize;
use serde_json::json;

use super::{ApiError, ApiResult, blocking_json};
use crate::{hub::Hub, permissions::RoomPermissionMode};

#[derive(Deserialize)]
pub(super) struct NewRoom {
    folder: Option<String>,
    #[serde(default)]
    providers: Vec<crate::hub::NewRoomProvider>,
    /// Give the room a Git worktree of its own.
    #[serde(default)]
    worktree: bool,
}

pub(super) async fn create_room(State(h): State<Arc<Hub>>, Json(r): Json<NewRoom>) -> ApiResult {
    if r.worktree {
        // Its own task: a client that disconnects must not leave a half-made worktree.
        let room = tokio::spawn(async move {
            let folder = r.folder.unwrap_or_default();
            h.create_worktree_room(&folder, &r.providers).await
        })
        .await??;
        return Ok(Json(
            serde_json::to_value(room).map_err(anyhow::Error::from)?,
        ));
    }
    blocking_json(h, move |h| {
        let folder = r.folder.as_deref().map(str::trim).unwrap_or_default();
        h.create_labels_room(folder, &r.providers)
    })
    .await
}

#[derive(Deserialize)]
pub(super) struct Folder {
    path: String,
}

pub(super) async fn folder_worktree(
    State(h): State<Arc<Hub>>,
    Query(folder): Query<Folder>,
) -> ApiResult {
    let found = h.folder_worktree(&folder.path).await?;
    Ok(Json(
        serde_json::to_value(found).map_err(anyhow::Error::from)?,
    ))
}

pub(super) async fn room_usage(State(h): State<Arc<Hub>>, Path(code): Path<String>) -> ApiResult {
    blocking_json(h, move |h| h.room_usage(&code)).await
}

pub(super) async fn list_rooms(State(h): State<Arc<Hub>>) -> ApiResult {
    blocking_json(h, |h| h.list_rooms()).await
}

pub(super) async fn room(State(h): State<Arc<Hub>>, Path(code): Path<String>) -> ApiResult {
    Ok(Json(h.run_blocking(move |h| h.room_detail(&code)).await?))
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
    blocking_json(h, move |h| h.rename_room(&code, &request.name)).await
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
    /// With Auto: continue a running Full access turn in Auto instead of stopping it for good.
    #[serde(default)]
    continue_turn: bool,
}

/// Whether the call comes from the desktop app that runs this Hub.
fn is_from_desktop(hub: &Hub, headers: &axum::http::HeaderMap) -> bool {
    headers
        .get("x-strix-owner")
        .and_then(|value| value.to_str().ok())
        .is_some_and(|key| hub.is_owner_key(key))
}

pub(super) async fn set_permission_mode(
    State(h): State<Arc<Hub>>,
    Path(code): Path<String>,
    headers: axum::http::HeaderMap,
    Json(request): Json<SetPermissionMode>,
) -> ApiResult {
    match request.permission_mode {
        RoomPermissionMode::Auto => {
            h.run_blocking(move |h| {
                if request.continue_turn {
                    h.continue_in_auto(&code)
                } else {
                    h.set_room_permission_mode(&code, request.permission_mode)
                }
            })
            .await?;
        }
        RoomPermissionMode::FullAccess => {
            if !request.confirm_full_access {
                return Err(ApiError::bad_request("Confirm Full access for this room"));
            }
            if !is_from_desktop(&h, &headers) {
                return Err(ApiError::bad_request(
                    "Full access can only be enabled from the Strix desktop app running this Hub",
                ));
            }
            h.run_blocking(move |h| h.grant_full_access(&code)).await?;
        }
    }
    Ok(Json(json!({"permission_mode": request.permission_mode})))
}

/// Restart the write turn that still runs in an earlier permission mode, if there is one.
pub(super) async fn apply_permission_mode(
    State(h): State<Arc<Hub>>,
    Path(code): Path<String>,
    headers: axum::http::HeaderMap,
) -> ApiResult {
    let from_desktop = is_from_desktop(&h, &headers);
    let restarted = h
        .run_blocking(move |h| h.apply_permission_mode(&code, from_desktop))
        .await?;
    Ok(Json(json!({"restarted": restarted})))
}

pub(super) async fn clear_full_access(
    State(h): State<Arc<Hub>>,
    Path(code): Path<String>,
) -> ApiResult {
    let mode = h.run_blocking(move |h| h.clear_full_access(&code)).await?;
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
    blocking_json(h, move |h| h.messages(&code, a.after)).await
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
    let id = h
        .run_blocking(move |h| h.post_user_with_attachments(&code, &s.text, &s.attachment_ids))
        .await?;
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
    h.run_blocking(move |h| h.set_pinned(&code, p.pinned))
        .await?;
    Ok(Json(json!({"ok": true})))
}

pub(super) async fn env(State(h): State<Arc<Hub>>, Path(code): Path<String>) -> ApiResult {
    Ok(Json(h.run_blocking(move |h| h.environment(&code)).await?))
}

/// Re-read git and PR right now.
pub(super) async fn refresh_env(State(h): State<Arc<Hub>>, Path(code): Path<String>) -> ApiResult {
    let tools = tokio::task::spawn_blocking(crate::watch::Tools::find).await?;
    let warning = crate::watch::refresh_room(&h, &tools, &code).await?;
    let mut env = h.run_blocking(move |h| h.environment(&code)).await?;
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
    let linked = h
        .run_blocking(move |h| h.link_pr_user(&code, &l.pr))
        .await?;
    Ok(Json(json!({"linked": linked})))
}

#[derive(Deserialize)]
pub(super) struct DefaultsQuery {
    #[serde(default)]
    scope: crate::hub::RoomScope,
}

pub(super) async fn room_defaults(
    State(h): State<Arc<Hub>>,
    Query(query): Query<DefaultsQuery>,
) -> ApiResult {
    blocking_json(h, move |h| h.room_defaults(query.scope)).await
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
    h.run_blocking(move |h| h.set_master(&code, body.member_id))
        .await?;
    Ok(Json(json!({"ok": true})))
}
