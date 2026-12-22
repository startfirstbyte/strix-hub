use std::sync::Arc;

use axum::{
    Json,
    extract::{Path, State},
};
use serde::Deserialize;
use serde_json::json;

use super::{ApiResult, blocking_json};
use crate::hub::Hub;

pub(super) async fn room_tasks(State(h): State<Arc<Hub>>, Path(code): Path<String>) -> ApiResult {
    blocking_json(h, move |h| h.room_tasks(&code)).await
}

#[derive(Deserialize)]
pub(super) struct TaskAction {
    action: String,
}

pub(super) async fn task_action(
    State(h): State<Arc<Hub>>,
    Path(id): Path<i64>,
    Json(body): Json<TaskAction>,
) -> ApiResult {
    h.run_blocking(move |h| h.task_action(id, &body.action))
        .await?;
    Ok(Json(json!({"ok": true})))
}
