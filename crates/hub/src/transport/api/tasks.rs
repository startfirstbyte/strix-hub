use std::sync::Arc;

use axum::{
    Json,
    extract::{Path, State},
};
use serde::Deserialize;
use serde_json::json;

use super::ApiResult;
use crate::hub::Hub;

pub(super) async fn room_tasks(State(h): State<Arc<Hub>>, Path(code): Path<String>) -> ApiResult {
    Ok(Json(json!(h.room_tasks(&code)?)))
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
    h.task_action(id, &body.action)?;
    Ok(Json(json!({"ok": true})))
}
