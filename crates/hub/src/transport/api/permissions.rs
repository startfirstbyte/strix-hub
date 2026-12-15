use std::sync::Arc;

use axum::{
    Json,
    extract::{Path, State},
};
use serde::Deserialize;
use serde_json::json;

use super::ApiResult;
use crate::hub::Hub;

/// Requests for authorization by the agent in the room (waiting and decided).
pub(super) async fn permissions(State(h): State<Arc<Hub>>, Path(code): Path<String>) -> ApiResult {
    Ok(Json(json!(h.permission_requests(&code)?)))
}

#[derive(Deserialize)]
pub(super) struct PermissionDecision {
    /// Once, always, always_role or deny
    decision: String,
    /// User rule corrected; empty = use the proposed rule
    rule: Option<String>,
    note: Option<String>,
}

pub(super) async fn decide_permission(
    State(h): State<Arc<Hub>>,
    Path(id): Path<i64>,
    Json(d): Json<PermissionDecision>,
) -> ApiResult {
    h.decide_permission(id, &d.decision, d.rule.as_deref(), d.note.as_deref())?;
    Ok(Json(json!({})))
}

/// The "always allow" rule is still in effect.
pub(super) async fn permission_rules(State(h): State<Arc<Hub>>, Path(id): Path<i64>) -> ApiResult {
    Ok(Json(json!(h.permission_rules(id)?)))
}

/// Retrieve a rule; the Strix rule entered into the Antigravity configuration and remove it from that file.
pub(super) async fn revoke_permission_rule(
    State(h): State<Arc<Hub>>,
    Path(id): Path<i64>,
) -> ApiResult {
    let r = h.revoke_rule(id)?;
    if r.provider == "antigravity"
        && !r.preexisting
        && r.written
        && let Err(e) = crate::agents::remove_agy_rule(&r.rule)
    {
        tracing::warn!(target: super::LOG_TARGET, rule_id = id, %e, "Could not remove rule from the Antigravity configuration");
    }
    Ok(Json(json!({})))
}
