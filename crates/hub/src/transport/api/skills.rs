//! The user manages the Skills library from the desktop app.

use std::sync::Arc;

use axum::{
    Json,
    extract::{Path, Query, State},
};
use serde::Deserialize;
use serde_json::json;

use super::{ApiResult, blocking_json};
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
    blocking_json(h, move |h| h.list_skills(query.archived)).await
}

pub(super) async fn skill(State(h): State<Arc<Hub>>, Path(id): Path<i64>) -> ApiResult {
    blocking_json(h, move |h| h.skill(id)).await
}

pub(super) async fn skill_revision(
    State(h): State<Arc<Hub>>,
    Path((id, revision)): Path<(i64, i64)>,
) -> ApiResult {
    blocking_json(h, move |h| h.skill_revision(id, revision)).await
}

pub(super) async fn skill_document(
    State(h): State<Arc<Hub>>,
    Path((id, revision, document_id)): Path<(i64, i64, i64)>,
) -> ApiResult {
    blocking_json(h, move |h| h.skill_document(id, revision, document_id)).await
}

pub(super) async fn skill_script(
    State(h): State<Arc<Hub>>,
    Path((id, revision, script_id)): Path<(i64, i64, i64)>,
) -> ApiResult {
    blocking_json(h, move |h| h.skill_script(id, revision, script_id)).await
}

pub(super) async fn create_skill(
    State(h): State<Arc<Hub>>,
    Json(draft): Json<SkillDraft>,
) -> ApiResult {
    blocking_json(h, move |h| h.create_skill(&draft)).await
}

pub(super) async fn edit_skill(
    State(h): State<Arc<Hub>>,
    Path(id): Path<i64>,
    Json(edit): Json<SkillEdit>,
) -> ApiResult {
    blocking_json(h, move |h| h.edit_skill(id, &edit)).await
}

pub(super) async fn archive_skill(State(h): State<Arc<Hub>>, Path(id): Path<i64>) -> ApiResult {
    blocking_json(h, move |h| h.archive_skill(id)).await
}

pub(super) async fn restore_skill(State(h): State<Arc<Hub>>, Path(id): Path<i64>) -> ApiResult {
    blocking_json(h, move |h| h.restore_skill(id)).await
}

pub(super) async fn set_skill_enabled(
    State(h): State<Arc<Hub>>,
    Path(id): Path<i64>,
    Json(body): Json<SkillEnabled>,
) -> ApiResult {
    blocking_json(h, move |h| h.set_skill_enabled(id, body.enabled)).await
}

pub(super) async fn skill_script_trusts(
    State(h): State<Arc<Hub>>,
    Path(id): Path<i64>,
) -> ApiResult {
    blocking_json(h, move |h| h.skill_script_trusts(id)).await
}

pub(super) async fn revoke_skill_script_trust(
    State(h): State<Arc<Hub>>,
    Path(id): Path<i64>,
) -> ApiResult {
    h.run_blocking(move |h| h.revoke_skill_script_trust(id))
        .await?;
    Ok(Json(json!({})))
}
