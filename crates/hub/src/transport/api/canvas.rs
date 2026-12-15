use std::sync::Arc;

use axum::{
    Json,
    extract::{Path, State},
    http::header,
    response::{IntoResponse, Response},
};
use serde::Deserialize;
use serde_json::json;

use super::{ApiError, ApiResult, SANDBOX_CSP};
use crate::hub::Hub;

pub(super) async fn canvas(State(h): State<Arc<Hub>>, Path(code): Path<String>) -> ApiResult {
    Ok(Json(h.canvas(&code)?))
}

pub(super) async fn canvas_file(
    State(h): State<Arc<Hub>>,
    Path((code, page, file)): Path<(String, String, String)>,
) -> Result<Response, ApiError> {
    let bytes = h.canvas_file(&code, &page, &file)?;
    Ok((
        [
            (header::CONTENT_TYPE, "text/html; charset=utf-8"),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
            (header::CONTENT_SECURITY_POLICY, SANDBOX_CSP),
            (header::CACHE_CONTROL, "no-store"),
        ],
        bytes,
    )
        .into_response())
}

#[derive(Deserialize)]
pub(super) struct CanvasComment {
    page: String,
    file: String,
    selector: Option<String>,
    text: String,
    /// Comment receiving role; default Designer
    role: Option<String>,
}

pub(super) async fn canvas_comment(
    State(h): State<Arc<Hub>>,
    Path(code): Path<String>,
    Json(c): Json<CanvasComment>,
) -> ApiResult {
    let id = h.canvas_comment(
        &code,
        &c.page,
        &c.file,
        c.selector.as_deref(),
        &c.text,
        c.role.as_deref(),
    )?;
    Ok(Json(json!({"id": id})))
}
