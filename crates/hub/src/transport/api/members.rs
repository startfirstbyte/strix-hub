use std::sync::Arc;

use axum::{
    Json,
    extract::{Path, State},
};
use serde::Deserialize;
use serde_json::json;

use super::{ApiResult, blocking_json};
use crate::hub::Hub;

pub(super) async fn remove_member(State(h): State<Arc<Hub>>, Path(id): Path<i64>) -> ApiResult {
    h.run_blocking(move |h| h.remove_member(id)).await?;
    Ok(Json(json!({"ok": true})))
}

pub(super) async fn list_labels(State(h): State<Arc<Hub>>) -> ApiResult {
    blocking_json(h, |h| h.list_labels()).await
}

#[derive(Deserialize)]
pub(super) struct NewLabel {
    name: String,
}

pub(super) async fn create_label(
    State(h): State<Arc<Hub>>,
    Json(body): Json<NewLabel>,
) -> ApiResult {
    blocking_json(h, move |h| h.create_label(&body.name)).await
}

fn deserialize_double_option<'de, T, D>(de: D) -> Result<Option<Option<T>>, D::Error>
where
    T: serde::Deserialize<'de>,
    D: serde::Deserializer<'de>,
{
    serde::Deserialize::deserialize(de).map(Some)
}

#[derive(Deserialize)]
pub(super) struct UpdateMemberLabels {
    label_ids: Vec<i64>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    model: Option<Option<String>>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    effort: Option<Option<String>>,
}

pub(super) async fn update_member_labels(
    State(h): State<Arc<Hub>>,
    Path(id): Path<i64>,
    Json(body): Json<UpdateMemberLabels>,
) -> ApiResult {
    h.run_blocking(move |h| {
        h.update_member_labels(
            id,
            &body.label_ids,
            body.model.as_ref().map(|o| o.as_deref()),
            body.effort.as_ref().map(|o| o.as_deref()),
        )
    })
    .await?;
    Ok(Json(json!({"ok": true})))
}
