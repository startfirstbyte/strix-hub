//! Token cục bộ và lớp chặn request: cần `Authorization: Bearer <token>`,
//! và từ chối mọi request có header `Origin` (tức là đến từ trình duyệt).

use std::{fs, path::Path};

use anyhow::Result;
use axum::{
    extract::{Request, State},
    http::{StatusCode, header},
    middleware::Next,
    response::{IntoResponse, Response},
};
use rand::RngCore;
use sha2::{Digest, Sha256};

pub fn hash(token: &str) -> String {
    hex::encode(Sha256::digest(token.as_bytes()))
}

/// Đọc token trong `<data_dir>/token`, tạo mới nếu chưa có.
pub fn load_or_create_token(data_dir: &Path) -> Result<String> {
    let path = data_dir.join("token");
    if let Ok(t) = fs::read_to_string(&path) {
        let t = t.trim().to_string();
        if !t.is_empty() {
            return Ok(t);
        }
    }
    let mut bytes = [0u8; 24];
    rand::rng().fill_bytes(&mut bytes);
    let token = format!("ah_{}", hex::encode(bytes));
    fs::write(&path, &token)?;
    Ok(token)
}

#[derive(Clone)]
pub struct Guard {
    pub token_hash: String,
}

pub async fn require_token(State(guard): State<Guard>, req: Request, next: Next) -> Response {
    if req.headers().contains_key(header::ORIGIN) {
        return (
            StatusCode::FORBIDDEN,
            "Hub không nhận request từ trình duyệt",
        )
            .into_response();
    }
    let ok = req
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .map(|t| constant_eq(&hash(t.trim()), &guard.token_hash))
        .unwrap_or(false);
    if !ok {
        return (
            StatusCode::UNAUTHORIZED,
            "thiếu hoặc sai token của Agent Hub",
        )
            .into_response();
    }
    next.run(req).await
}

fn constant_eq(a: &str, b: &str) -> bool {
    a.len() == b.len()
        && a.bytes()
            .zip(b.bytes())
            .fold(0u8, |acc, (x, y)| acc | (x ^ y))
            == 0
}
