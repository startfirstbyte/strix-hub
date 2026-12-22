use std::sync::Arc;

use axum::{
    Json,
    extract::{Path, Query, State},
    http::header,
    response::{IntoResponse, Response},
};
use base64::Engine;
use serde::Deserialize;
use serde_json::json;

use super::{ApiError, ApiResult, blocking_json};
use crate::hub::Hub;

pub(super) async fn files(State(h): State<Arc<Hub>>, Path(code): Path<String>) -> ApiResult {
    blocking_json(h, move |h| h.attachments(&code)).await
}

#[derive(Deserialize)]
pub(super) struct UploadFile {
    pub(super) name: String,
    pub(super) mime: Option<String>,
    pub(super) data_base64: String,
}

pub(super) async fn upload_file(
    State(h): State<Arc<Hub>>,
    Path(code): Path<String>,
    Json(f): Json<UploadFile>,
) -> ApiResult {
    let view = tokio::task::spawn_blocking(move || -> Result<_, ApiError> {
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(f.data_base64.trim())
            .map_err(|e| ApiError::bad_request(format!("Invalid file data: {e}")))?;
        h.upload_user_file(&code, &f.name, f.mime.as_deref(), &bytes)
            .map_err(ApiError::from)
    })
    .await??;
    Ok(Json(json!(view)))
}

/// Leave a file that the user uploaded but did not send.
pub(super) async fn delete_file(
    State(h): State<Arc<Hub>>,
    Path((code, id)): Path<(String, i64)>,
) -> ApiResult {
    h.run_blocking(move |h| h.delete_unsent_file(&code, id))
        .await?;
    Ok(Json(json!({"ok": true})))
}

/// Header for content written by agent: not to run with origin, not to guess type.
pub const SANDBOX_CSP: &str = "sandbox allow-scripts; default-src 'none'; img-src data: blob:; style-src 'unsafe-inline'; script-src 'unsafe-inline'; font-src data:";

/// Header only accepts ASCII (marked names that both respond to error 500): `filename` instead of characters
/// Unlike `_`, `filename*` (RFC 6266) holds the actual name as a UTF-8 code percentage.
pub(super) fn content_disposition(name: &str) -> String {
    let ascii: String = name
        .chars()
        .map(|c| match c {
            '"' | '\\' => '_',
            ' '..='~' => c,
            _ => '_',
        })
        .collect();
    let encoded: String = name
        .bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
                (b as char).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect();
    format!("inline; filename=\"{ascii}\"; filename*=UTF-8''{encoded}")
}

pub(super) async fn file_content(
    State(h): State<Arc<Hub>>,
    Path(id): Path<i64>,
) -> Result<Response, ApiError> {
    let (name, mime, bytes) = h.run_blocking(move |h| h.attachment_content(id)).await?;
    Ok((
        [
            (header::CONTENT_TYPE, mime),
            (header::CONTENT_DISPOSITION, content_disposition(&name)),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff".into()),
            (header::CONTENT_SECURITY_POLICY, SANDBOX_CSP.into()),
        ],
        bytes,
    )
        .into_response())
}

#[derive(Default, Deserialize)]
#[serde(default)]
pub(super) struct ProjectQuery {
    dir: String,
    q: String,
    ignored: u8,
}

pub(super) async fn project_files(
    State(h): State<Arc<Hub>>,
    Path(code): Path<String>,
    Query(query): Query<ProjectQuery>,
) -> ApiResult {
    Ok(Json(json!(
        h.project_files_blocking(code, query.dir, query.q, query.ignored == 1)
            .await?
    )))
}

#[derive(Deserialize)]
pub(super) struct LinkProjectFile {
    path: String,
    #[serde(default)]
    confirm_sensitive: bool,
}

pub(super) async fn link_file(
    State(h): State<Arc<Hub>>,
    Path(code): Path<String>,
    Json(file): Json<LinkProjectFile>,
) -> ApiResult {
    blocking_json(h, move |h| {
        h.link_project_file(&code, &file.path, file.confirm_sensitive)
    })
    .await
}
