//! Management API for the desktop app and the `strix` CLI.
//! The Hub serves it over HTTP.

mod agents;
mod canvas;
mod files;
mod mcp_servers;
mod members;
mod permissions;
mod projects;
mod rooms;
mod skills;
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

use crate::{
    hub::{Hub, ProjectNotFound, RoomNotFound},
    skills::SkillNotFound,
};

const LOG_TARGET: &str = module_path!();

pub(crate) fn router(hub: Arc<Hub>) -> Router {
    router_with_provider_cache(hub, Arc::clone(&agents::PROVIDERS_CACHE))
}

fn router_with_provider_cache(hub: Arc<Hub>, cache: Arc<ProviderCache>) -> Router {
    Router::new()
        .merge(mcp_servers::routes(hub.clone()))
        .route("/rooms", get(rooms::list_rooms).post(rooms::create_room))
        .route("/rooms/{code}", get(rooms::room).delete(rooms::delete_room))
        .route("/rooms/{code}/name", post(rooms::rename_room))
        .route(
            "/rooms/{code}/messages",
            get(rooms::messages).post(rooms::say),
        )
        .route("/rooms/{code}/master", post(rooms::set_master))
        .route("/rooms/{code}/tasks", get(tasks::room_tasks))
        .route("/tasks/{id}", post(tasks::task_action))
        .route("/rooms/{code}/pin", post(rooms::set_pinned))
        .route(
            "/rooms/{code}/permission-mode",
            post(rooms::set_permission_mode).delete(rooms::clear_full_access),
        )
        .route(
            "/rooms/{code}/permission-mode/apply",
            post(rooms::apply_permission_mode),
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
        .route("/rooms/{code}/project-files", get(files::project_files))
        .route("/rooms/{code}/files/link", post(files::link_file))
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
        .route("/providers/{provider}/usage", get(agents::provider_usage))
        .route("/rooms/{code}/usage", get(rooms::room_usage))
        .route(
            "/labels",
            get(members::list_labels).post(members::create_label),
        )
        .route("/room-defaults", get(rooms::room_defaults))
        .route("/folders/worktree", get(rooms::folder_worktree))
        .merge(skill_routes())
        .route("/members/{id}/restart", post(agents::restart_agent))
        .route("/members/{id}/resume", post(agents::resume_agent))
        .route("/members/{id}/answer", post(agents::send_now))
        .route("/members/{id}/labels", post(members::update_member_labels))
        .route("/members/{id}/remove", post(members::remove_member))
        .route("/rooms/{code}/permissions", get(permissions::permissions))
        .route("/permissions/{id}", post(permissions::decide_permission))
        .route(
            "/projects/{id}",
            post(projects::update_project).delete(projects::delete_project),
        )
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

/// The Skills library routes of the desktop app.
fn skill_routes() -> Router<Arc<Hub>> {
    Router::new()
        .route(
            "/skills",
            get(skills::list_skills).post(skills::create_skill),
        )
        .route("/skills/{id}", get(skills::skill).post(skills::edit_skill))
        .route(
            "/skills/{id}/revisions/{revision}",
            get(skills::skill_revision),
        )
        .route(
            "/skills/{id}/revisions/{revision}/documents/{document_id}",
            get(skills::skill_document),
        )
        .route(
            "/skills/{id}/revisions/{revision}/scripts/{script_id}",
            get(skills::skill_script),
        )
        .route(
            "/skills/{id}/script-trusts",
            get(skills::skill_script_trusts),
        )
        .route(
            "/skill-script-trusts/{id}",
            delete(skills::revoke_skill_script_trust),
        )
        .route("/skills/{id}/archive", post(skills::archive_skill))
        .route("/skills/{id}/restore", post(skills::restore_skill))
        .route("/skills/{id}/enabled", post(skills::set_skill_enabled))
}

#[derive(Debug)]
pub(super) enum ApiError {
    BadRequest(String),
    NotFound(String),
    Internal { kind: &'static str, message: String },
}

impl ApiError {
    pub(super) fn bad_request(message: impl Into<String>) -> Self {
        Self::BadRequest(message.into())
    }

    #[cfg(test)]
    pub(super) fn not_found(message: impl Into<String>) -> Self {
        Self::NotFound(message.into())
    }

    pub(super) fn internal(kind: &'static str, message: impl Into<String>) -> Self {
        Self::Internal {
            kind,
            message: message.into(),
        }
    }
}

fn is_internal_sqlite_error(error: &rusqlite::Error) -> bool {
    match error {
        rusqlite::Error::QueryReturnedNoRows => false,
        rusqlite::Error::SqliteFailure(sqlite, _)
            if sqlite.code == rusqlite::ErrorCode::ConstraintViolation =>
        {
            false
        }
        _ => true,
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let (status, message) = match self {
            Self::BadRequest(message) => (StatusCode::BAD_REQUEST, message),
            Self::NotFound(message) => (StatusCode::NOT_FOUND, message),
            Self::Internal { kind, message } => {
                tracing::error!(
                    target: LOG_TARGET,
                    error_kind = kind,
                    "HTTP API request failed with internal error"
                );
                (StatusCode::INTERNAL_SERVER_ERROR, message)
            }
        };
        (status, Json(json!({ "error": message }))).into_response()
    }
}

impl From<anyhow::Error> for ApiError {
    fn from(error: anyhow::Error) -> Self {
        if error.chain().any(|cause| {
            cause.is::<RoomNotFound>()
                || cause.is::<ProjectNotFound>()
                || cause.is::<SkillNotFound>()
                || cause.is::<crate::mcp_servers::McpServerNotFound>()
                || cause.is::<crate::mcp_servers::McpProposalNotFound>()
        }) {
            return Self::NotFound(error.to_string());
        }
        if error
            .chain()
            .any(|cause| cause.is::<tokio::task::JoinError>())
        {
            return Self::internal("task_join", error.to_string());
        }
        if error
            .chain()
            .any(|cause| cause.is::<crate::files::StorageError>())
        {
            return Self::internal("storage", error.to_string());
        }
        if error.chain().any(|cause| {
            cause
                .downcast_ref::<rusqlite::Error>()
                .is_some_and(is_internal_sqlite_error)
        }) {
            return Self::internal("database", error.to_string());
        }
        // Keep unclassified domain errors as 400 until domain methods return typed errors.
        Self::BadRequest(error.to_string())
    }
}

impl From<serde_json::Error> for ApiError {
    fn from(error: serde_json::Error) -> Self {
        Self::BadRequest(error.to_string())
    }
}

impl From<tokio::task::JoinError> for ApiError {
    fn from(error: tokio::task::JoinError) -> Self {
        Self::internal("task_join", error.to_string())
    }
}

pub(super) type ApiResult = Result<Json<serde_json::Value>, ApiError>;

pub(super) async fn blocking_json<T, F>(hub: Arc<Hub>, work: F) -> ApiResult
where
    T: serde::Serialize + Send + 'static,
    F: FnOnce(&Hub) -> anyhow::Result<T> + Send + 'static,
{
    let value = hub.run_blocking(work).await?;
    Ok(Json(json!(value)))
}
