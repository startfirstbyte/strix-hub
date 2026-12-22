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
    Ok(Json(h.run_blocking(move |h| h.canvas(&code)).await?))
}

pub(super) async fn canvas_file(
    State(h): State<Arc<Hub>>,
    Path((code, page, file)): Path<(String, String, String)>,
) -> Result<Response, ApiError> {
    let bytes = h
        .run_blocking(move |h| h.canvas_file(&code, &page, &file))
        .await?;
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
}

pub(super) async fn canvas_comment(
    State(h): State<Arc<Hub>>,
    Path(code): Path<String>,
    Json(c): Json<CanvasComment>,
) -> ApiResult {
    let id = h
        .run_blocking(move |h| {
            h.canvas_comment(&code, &c.page, &c.file, c.selector.as_deref(), &c.text)
        })
        .await?;
    Ok(Json(json!({"id": id})))
}
