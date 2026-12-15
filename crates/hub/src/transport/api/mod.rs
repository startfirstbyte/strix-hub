//! Management API for the desktop app and the `strix` CLI.
//! The Hub serves it over HTTP.

mod agents;
mod canvas;
mod files;
mod members;
mod permissions;
mod rooms;
mod tasks;
#[cfg(test)]
mod tests;

pub(crate) use agents::ProviderCache;
pub use files::SANDBOX_CSP;

use std::sync::Arc;

use axum::{
    Json, Router,
    extract::DefaultBodyLimit,
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::{delete, get, post},
};
use serde_json::json;

use crate::hub::{Hub, RoomNotFound};

const LOG_TARGET: &str = module_path!();

pub fn router(hub: Arc<Hub>) -> Router {
    router_with_provider_cache(hub, Arc::clone(&agents::PROVIDERS_CACHE))
}

fn router_with_provider_cache(hub: Arc<Hub>, cache: Arc<ProviderCache>) -> Router {
    Router::new()
        .route("/rooms", get(rooms::list_rooms).post(rooms::create_room))
        .route("/rooms/{code}", get(rooms::room).delete(rooms::delete_room))
        .route("/rooms/{code}/name", post(rooms::rename_room))
        .route(
            "/rooms/{code}/messages",
            get(rooms::messages).post(rooms::say),
        )
        .route("/rooms/{code}/writer", post(rooms::set_writer))
        .route("/rooms/{code}/master", post(rooms::set_master))
        .route("/rooms/{code}/tasks", get(tasks::room_tasks))
        .route("/tasks/{id}", post(tasks::task_action))
        .route("/rooms/{code}/pin", post(rooms::set_pinned))
        .route(
            "/rooms/{code}/permission-mode",
            post(rooms::set_permission_mode).delete(rooms::clear_full_access),
        )
        .route("/rooms/{code}/env", get(rooms::env))
        .route("/rooms/{code}/env/refresh", post(rooms::refresh_env))
        .route("/rooms/{code}/prs", post(rooms::link_pr))
        .route(
            "/rooms/{code}/files",
            get(files::files)
                .post(files::upload_file)
                .layer(DefaultBodyLimit::max(40 * 1024 * 1024)),
        )
        .route("/rooms/{code}/files/{id}", delete(files::delete_file))
        .route("/files/{id}", get(files::file_content))
        .route("/rooms/{code}/canvas", get(canvas::canvas))
        .route(
            "/rooms/{code}/canvas/comments",
            post(canvas::canvas_comment),
        )
        .route(
            "/rooms/{code}/canvas/{page}/{file}",
            get(canvas::canvas_file),
        )
        .route("/rooms/{code}/agents", post(agents::launch_agent))
        .merge(
            Router::new()
                .route("/providers", get(agents::providers))
                .route(
                    "/providers/{provider}/refresh",
                    post(agents::refresh_provider),
                )
                .with_state(cache),
        )
        .route(
            "/labels",
            get(members::list_labels).post(members::create_label),
        )
        .route("/room-defaults", get(rooms::room_defaults))
        .route("/roles", get(members::roles).post(members::create_role))
        .route(
            "/roles/library",
            get(members::role_library).post(members::add_library_role),
        )
        .route("/roles/{id}", post(members::update_role))
        .route("/members/{id}/restart", post(agents::restart_agent))
        .route("/members/{id}/resume", post(agents::resume_agent))
        .route("/members/{id}/role", post(members::assign_role))
        .route("/members/{id}/labels", post(members::update_member_labels))
        .route("/members/{id}/remove", post(members::remove_member))
        .route("/handoffs/{id}", post(members::decide_handoff))
        .route("/rooms/{code}/permissions", get(permissions::permissions))
        .route("/permissions/{id}", post(permissions::decide_permission))
        .route(
            "/projects/{id}/permission-rules",
            get(permissions::permission_rules),
        )
        .route(
            "/permission-rules/{id}",
            delete(permissions::revoke_permission_rule),
        )
        .with_state(hub)
}

pub(super) struct ApiError(anyhow::Error);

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

pub(super) type ApiResult = Result<Json<serde_json::Value>, ApiError>;
