//! Authenticate requests with a local `Authorization: Bearer <token>` header.
//! Requests with an `Origin` header are rejected.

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

pub(crate) fn hash(token: &str) -> String {
    hex::encode(Sha256::digest(token.as_bytes()))
}

/// Read tokens in `<data_dir>/token`, create new ones if you haven't already.
pub fn load_or_create_token(data_dir: &Path) -> Result<String> {
    let path = data_dir.join("token");
    if let Ok(t) = fs::read_to_string(&path) {
        let t = t.trim().to_string();
        if !t.is_empty() {
            return Ok(t);
        }
    }
    let token = new_token();
    fs::write(&path, &token)?;
    Ok(token)
}

/// A random secret.
pub fn new_token() -> String {
    let mut bytes = [0u8; 24];
    rand::rng().fill_bytes(&mut bytes);
    format!("ah_{}", hex::encode(bytes))
}

#[derive(Clone)]
pub(crate) struct Guard {
    pub(crate) token_hashes: Vec<String>,
}

pub(crate) async fn require_token(
    State(guard): State<Guard>,
    req: Request,
    next: Next,
) -> Response {
    if req.headers().contains_key(header::ORIGIN) {
        return (
            StatusCode::FORBIDDEN,
            "The Hub does not accept browser requests",
        )
            .into_response();
    }
    let ok = req
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .map(|t| {
            let got = hash(t.trim());
            guard
                .token_hashes
                .iter()
                .any(|want| constant_eq(&got, want))
        })
        .unwrap_or(false);
    if !ok {
        return (StatusCode::UNAUTHORIZED, "Missing or invalid Strix token").into_response();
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
