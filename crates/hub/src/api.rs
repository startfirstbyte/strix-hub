//! API quản lý cho người dùng (giao diện Tauri sẽ gọi qua lệnh nội bộ; tạm thời
//! dùng qua HTTP và lệnh `agenthub` trong terminal).

use std::sync::Arc;

use axum::{
    Json, Router,
    extract::{Path, Query, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::{get, post},
};
use serde::Deserialize;
use serde_json::json;

use crate::hub::Hub;

pub fn router(hub: Arc<Hub>) -> Router {
    Router::new()
        .route("/rooms", get(list_rooms).post(create_room))
        .route("/rooms/{code}", get(room))
        .route("/rooms/{code}/messages", get(messages).post(say))
        .route("/rooms/{code}/writer", post(set_writer))
        .route("/rooms/{code}/digests", get(digests))
        .route("/rooms/{code}/ask", post(ask))
        .route("/members/{id}/role", post(assign_role))
        .route("/members/{id}/remove", post(remove_member))
        .route("/members/{id}/replace", post(replace_member))
        .route("/handoffs/{id}", post(decide_handoff))
        .route("/memory/{id}", post(decide_memory))
        .with_state(hub)
}

struct ApiError(anyhow::Error);

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (
            StatusCode::BAD_REQUEST,
            Json(json!({"error": self.0.to_string()})),
        )
            .into_response()
    }
}

impl<E: Into<anyhow::Error>> From<E> for ApiError {
    fn from(e: E) -> Self {
        Self(e.into())
    }
}

type ApiResult = Result<Json<serde_json::Value>, ApiError>;

#[derive(Deserialize)]
struct NewRoom {
    #[serde(default)]
    name: String,
    #[serde(default)]
    goal: String,
    folder: Option<String>,
    #[serde(default = "review")]
    mode: String,
}

fn review() -> String {
    "review".into()
}

async fn create_room(State(h): State<Arc<Hub>>, Json(r): Json<NewRoom>) -> ApiResult {
    Ok(Json(json!(h.create_room(
        &r.name,
        &r.goal,
        r.folder.as_deref(),
        &r.mode
    )?)))
}

async fn list_rooms(State(h): State<Arc<Hub>>) -> ApiResult {
    Ok(Json(json!(h.list_rooms()?)))
}

async fn room(State(h): State<Arc<Hub>>, Path(code): Path<String>) -> ApiResult {
    Ok(Json(json!({
        "room": h.room_info(&code)?,
        "members": h.members(&code)?,
        "handoffs": h.handoffs(&code)?,
    })))
}

#[derive(Deserialize)]
struct After {
    #[serde(default)]
    after: i64,
}

async fn messages(
    State(h): State<Arc<Hub>>,
    Path(code): Path<String>,
    Query(a): Query<After>,
) -> ApiResult {
    Ok(Json(json!(h.messages(&code, a.after)?)))
}

#[derive(Deserialize)]
struct Say {
    text: String,
}

/// Ô nhắn của người dùng: không gọi `@vai` thì gửi cho thư ký, có thì gửi vào phòng.
async fn say(State(h): State<Arc<Hub>>, Path(code): Path<String>, Json(s): Json<Say>) -> ApiResult {
    let (to, id) = h.user_message(&code, &s.text)?;
    Ok(Json(json!({"to": to, "id": id})))
}

#[derive(Deserialize)]
struct Writer {
    member_id: i64,
}

async fn set_writer(
    State(h): State<Arc<Hub>>,
    Path(code): Path<String>,
    Json(w): Json<Writer>,
) -> ApiResult {
    h.set_writer(&code, w.member_id)?;
    Ok(Json(json!({"ok": true})))
}

async fn digests(State(h): State<Arc<Hub>>, Path(code): Path<String>) -> ApiResult {
    Ok(Json(json!(h.digests(&code)?)))
}

#[derive(Deserialize)]
struct Role {
    /// Tên vai; bỏ trống = Chỉ quan sát
    role: Option<String>,
}

async fn assign_role(
    State(h): State<Arc<Hub>>,
    Path(id): Path<i64>,
    Json(r): Json<Role>,
) -> ApiResult {
    h.assign_role(id, r.role.as_deref())?;
    Ok(Json(json!({"ok": true})))
}

#[derive(Deserialize)]
struct Decision {
    approve: bool,
}

async fn decide_handoff(
    State(h): State<Arc<Hub>>,
    Path(id): Path<i64>,
    Json(d): Json<Decision>,
) -> ApiResult {
    h.decide_handoff(id, d.approve)?;
    Ok(Json(json!({"ok": true})))
}

async fn decide_memory(
    State(h): State<Arc<Hub>>,
    Path(id): Path<i64>,
    Json(d): Json<Decision>,
) -> ApiResult {
    h.decide_memory(id, d.approve)?;
    Ok(Json(json!({"ok": true})))
}

async fn ask(State(h): State<Arc<Hub>>, Path(code): Path<String>, Json(s): Json<Say>) -> ApiResult {
    Ok(Json(json!({"id": h.ask(&code, &s.text)?})))
}

async fn remove_member(State(h): State<Arc<Hub>>, Path(id): Path<i64>) -> ApiResult {
    h.remove_member(id)?;
    Ok(Json(json!({"ok": true})))
}

async fn replace_member(State(h): State<Arc<Hub>>, Path(id): Path<i64>) -> ApiResult {
    Ok(Json(json!({"invite_text": h.replacement_invite(id)?})))
}
