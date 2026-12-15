use std::sync::Arc;

use axum::{
    Json,
    extract::{Path, State},
};
use serde::Deserialize;
use serde_json::json;

use super::ApiResult;
use crate::hub::Hub;

#[derive(Deserialize)]
pub(super) struct Role {
    /// role name; empty = Just observe
    role: Option<String>,
}

pub(super) async fn assign_role(
    State(h): State<Arc<Hub>>,
    Path(id): Path<i64>,
    Json(r): Json<Role>,
) -> ApiResult {
    h.assign_role(id, r.role.as_deref())?;
    Ok(Json(json!({"ok": true})))
}

#[derive(Deserialize)]
pub(super) struct Decision {
    approve: bool,
}

pub(super) async fn decide_handoff(
    State(h): State<Arc<Hub>>,
    Path(id): Path<i64>,
    Json(d): Json<Decision>,
) -> ApiResult {
    h.decide_handoff(id, d.approve)?;
    Ok(Json(json!({"ok": true})))
}

pub(super) async fn remove_member(State(h): State<Arc<Hub>>, Path(id): Path<i64>) -> ApiResult {
    h.remove_member(id)?;
    Ok(Json(json!({"ok": true})))
}

pub(super) async fn roles(State(h): State<Arc<Hub>>) -> ApiResult {
    Ok(Json(json!(h.roles()?)))
}

#[derive(Deserialize)]
pub(super) struct NewRole {
    name: String,
    instructions: String,
}

pub(super) async fn create_role(State(h): State<Arc<Hub>>, Json(r): Json<NewRole>) -> ApiResult {
    Ok(Json(
        json!({"id": h.create_role(&r.name, &r.instructions)?}),
    ))
}

pub(super) async fn role_library(State(h): State<Arc<Hub>>) -> ApiResult {
    Ok(Json(json!(h.role_library()?)))
}

#[derive(Deserialize)]
pub(super) struct FromLibrary {
    id: String,
}

pub(super) async fn add_library_role(
    State(h): State<Arc<Hub>>,
    Json(r): Json<FromLibrary>,
) -> ApiResult {
    Ok(Json(json!({"id": h.add_library_role(&r.id)?})))
}

#[derive(Deserialize)]
pub(super) struct RoleText {
    instructions: String,
}

pub(super) async fn update_role(
    State(h): State<Arc<Hub>>,
    Path(id): Path<i64>,
    Json(r): Json<RoleText>,
) -> ApiResult {
    h.update_role(id, &r.instructions)?;
    Ok(Json(json!({"ok": true})))
}

pub(super) async fn list_labels(State(h): State<Arc<Hub>>) -> ApiResult {
    Ok(Json(json!(h.list_labels()?)))
}

#[derive(Deserialize)]
pub(super) struct NewLabel {
    name: String,
}

pub(super) async fn create_label(
    State(h): State<Arc<Hub>>,
    Json(body): Json<NewLabel>,
) -> ApiResult {
    Ok(Json(json!(h.create_label(&body.name)?)))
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
    h.update_member_labels(
        id,
        &body.label_ids,
        body.model.as_ref().map(|o| o.as_deref()),
        body.effort.as_ref().map(|o| o.as_deref()),
    )?;
    Ok(Json(json!({"ok": true})))
}
