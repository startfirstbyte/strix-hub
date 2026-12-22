//! The user renames, moves, or deletes a project from the sidebar.

use std::sync::Arc;

use axum::{
    Json,
    extract::{Path, State},
};
use serde_json::json;

use super::{ApiResult, blocking_json};
use crate::hub::{Hub, ProjectChange};

pub(super) async fn update_project(
    State(h): State<Arc<Hub>>,
    Path(id): Path<i64>,
    Json(change): Json<ProjectChange>,
) -> ApiResult {
    blocking_json(h, move |h| h.update_project(id, &change)).await
}

pub(super) async fn delete_project(State(h): State<Arc<Hub>>, Path(id): Path<i64>) -> ApiResult {
    // Its own task: a client that disconnects must not skip the cleanup after the first room.
    let deleted_rooms = tokio::spawn(async move { h.delete_project(id).await }).await??;
    Ok(Json(json!({ "deleted_rooms": deleted_rooms })))
}
