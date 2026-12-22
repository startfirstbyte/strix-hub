//! The user manages the Skills library from the desktop app.

use std::sync::Arc;

use axum::{
    Json,
    extract::{Path, Query, State},
};
use serde::Deserialize;
use serde_json::json;

use super::ApiResult;
use crate::{
    hub::Hub,
    skills::{SkillDraft, SkillEdit},
};

#[derive(Deserialize)]
pub(super) struct SkillEnabled {
    enabled: bool,
}

#[derive(Deserialize)]
pub(super) struct SkillListQuery {
    #[serde(default)]
    archived: bool,
}

pub(super) async fn list_skills(
    State(h): State<Arc<Hub>>,
    Query(query): Query<SkillListQuery>,
) -> ApiResult {
    Ok(Json(json!(h.list_skills(query.archived)?)))
}

pub(super) async fn skill(State(h): State<Arc<Hub>>, Path(id): Path<i64>) -> ApiResult {
    Ok(Json(json!(h.skill(id)?)))
}

pub(super) async fn skill_revision(
    State(h): State<Arc<Hub>>,
    Path((id, revision)): Path<(i64, i64)>,
) -> ApiResult {
    Ok(Json(json!(h.skill_revision(id, revision)?)))
}

pub(super) async fn skill_document(
    State(h): State<Arc<Hub>>,
    Path((id, revision, document_id)): Path<(i64, i64, i64)>,
) -> ApiResult {
    Ok(Json(json!(h.skill_document(id, revision, document_id)?)))
}

pub(super) async fn skill_script(
    State(h): State<Arc<Hub>>,
    Path((id, revision, script_id)): Path<(i64, i64, i64)>,
) -> ApiResult {
    Ok(Json(json!(h.skill_script(id, revision, script_id)?)))
}

pub(super) async fn create_skill(
    State(h): State<Arc<Hub>>,
    Json(draft): Json<SkillDraft>,
) -> ApiResult {
    Ok(Json(json!(h.create_skill(&draft)?)))
}

pub(super) async fn edit_skill(
    State(h): State<Arc<Hub>>,
    Path(id): Path<i64>,
    Json(edit): Json<SkillEdit>,
) -> ApiResult {
    Ok(Json(json!(h.edit_skill(id, &edit)?)))
}

pub(super) async fn archive_skill(State(h): State<Arc<Hub>>, Path(id): Path<i64>) -> ApiResult {
    Ok(Json(json!(h.archive_skill(id)?)))
}

pub(super) async fn restore_skill(State(h): State<Arc<Hub>>, Path(id): Path<i64>) -> ApiResult {
    Ok(Json(json!(h.restore_skill(id)?)))
}

pub(super) async fn set_skill_enabled(
    State(h): State<Arc<Hub>>,
    Path(id): Path<i64>,
    Json(body): Json<SkillEnabled>,
) -> ApiResult {
    Ok(Json(json!(h.set_skill_enabled(id, body.enabled)?)))
}

pub(super) async fn skill_script_trusts(
    State(h): State<Arc<Hub>>,
    Path(id): Path<i64>,
) -> ApiResult {
    Ok(Json(json!(h.skill_script_trusts(id)?)))
}

pub(super) async fn revoke_skill_script_trust(
    State(h): State<Arc<Hub>>,
    Path(id): Path<i64>,
) -> ApiResult {
    h.revoke_skill_script_trust(id)?;
    Ok(Json(json!({})))
}
