//! API quản lý cho người dùng (giao diện Tauri sẽ gọi qua lệnh nội bộ; tạm thời
//! dùng qua HTTP và lệnh `strix` trong terminal).

use std::sync::Arc;

use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, Path, Query, State},
    http::{StatusCode, header},
    response::{IntoResponse, Response},
    routing::{delete, get, post},
};
use base64::Engine;
use serde::Deserialize;
use serde_json::json;

use crate::hub::Hub;

pub fn router(hub: Arc<Hub>) -> Router {
    Router::new()
        .route("/rooms", get(list_rooms).post(create_room))
        .route("/rooms/{code}", get(room))
        .route("/rooms/{code}/messages", get(messages).post(say))
        .route("/rooms/{code}/writer", post(set_writer))
        .route("/rooms/{code}/pin", post(set_pinned))
        .route("/rooms/{code}/env", get(env))
        .route("/rooms/{code}/env/refresh", post(refresh_env))
        .route("/rooms/{code}/prs", post(link_pr))
        .route(
            "/rooms/{code}/files",
            get(files)
                .post(upload_file)
                .layer(DefaultBodyLimit::max(40 * 1024 * 1024)),
        )
        .route("/rooms/{code}/files/{id}", delete(delete_file))
        .route("/files/{id}", get(file_content))
        .route("/rooms/{code}/canvas", get(canvas))
        .route("/rooms/{code}/canvas/comments", post(canvas_comment))
        .route("/rooms/{code}/canvas/{page}/{file}", get(canvas_file))
        .route("/rooms/{code}/agents", post(launch_agent))
        .route("/providers", get(providers))
        .route("/roles", get(roles).post(create_role))
        .route("/roles/library", get(role_library).post(add_library_role))
        .route("/roles/{id}", post(update_role))
        .route("/members/{id}/restart", post(restart_agent))
        .route("/members/{id}/resume", post(resume_agent))
        .route("/members/{id}/role", post(assign_role))
        .route("/members/{id}/remove", post(remove_member))
        .route("/members/{id}/replace", post(replace_member))
        .route("/handoffs/{id}", post(decide_handoff))
        .route("/rooms/{code}/permissions", get(permissions))
        .route("/permissions/{id}", post(decide_permission))
        .route("/projects/{id}/permission-rules", get(permission_rules))
        .route("/permission-rules/{id}", delete(revoke_permission_rule))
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
        // null = đủ RAM; có giá trị là Strix đang tạm dừng mở lượt mới.
        "memory_pause": h.memory_pause(),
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
    #[serde(default)]
    text: String,
    #[serde(default)]
    attachment_ids: Vec<i64>,
}

/// Ô nhắn của người dùng: đăng tin vào phòng (kèm file đính kèm nếu có).
async fn say(State(h): State<Arc<Hub>>, Path(code): Path<String>, Json(s): Json<Say>) -> ApiResult {
    let id = h.post_user_with_attachments(&code, &s.text, &s.attachment_ids)?;
    Ok(Json(json!({"id": id})))
}

#[derive(Deserialize)]
struct Writer {
    /// null = ai cũng được ghi file
    member_id: Option<i64>,
}

async fn set_writer(
    State(h): State<Arc<Hub>>,
    Path(code): Path<String>,
    Json(w): Json<Writer>,
) -> ApiResult {
    h.set_writer(&code, w.member_id)?;
    Ok(Json(json!({"ok": true})))
}

#[derive(Deserialize)]
struct Pin {
    pinned: bool,
}

async fn set_pinned(
    State(h): State<Arc<Hub>>,
    Path(code): Path<String>,
    Json(p): Json<Pin>,
) -> ApiResult {
    h.set_pinned(&code, p.pinned)?;
    Ok(Json(json!({"ok": true})))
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

/// Các yêu cầu cấp quyền của agent trong phòng (đang chờ và đã quyết định).
async fn permissions(State(h): State<Arc<Hub>>, Path(code): Path<String>) -> ApiResult {
    Ok(Json(json!(h.permission_requests(&code)?)))
}

#[derive(Deserialize)]
struct PermissionDecision {
    /// once, always, always_role hoặc deny
    decision: String,
    /// Quy tắc người dùng đã sửa; bỏ trống = dùng quy tắc đề xuất
    rule: Option<String>,
    note: Option<String>,
}

async fn decide_permission(
    State(h): State<Arc<Hub>>,
    Path(id): Path<i64>,
    Json(d): Json<PermissionDecision>,
) -> ApiResult {
    h.decide_permission(id, &d.decision, d.rule.as_deref(), d.note.as_deref())?;
    Ok(Json(json!({})))
}

/// Quy tắc "luôn cho phép" còn hiệu lực của dự án.
async fn permission_rules(State(h): State<Arc<Hub>>, Path(id): Path<i64>) -> ApiResult {
    Ok(Json(json!(h.permission_rules(id)?)))
}

/// Thu hồi một quy tắc; quy tắc Strix đã ghi vào cấu hình Antigravity thì gỡ khỏi file đó.
async fn revoke_permission_rule(State(h): State<Arc<Hub>>, Path(id): Path<i64>) -> ApiResult {
    let r = h.revoke_rule(id)?;
    if r.provider == "antigravity" && !r.preexisting && r.written {
        if let Err(e) = crate::agents::remove_agy_rule(&r.rule) {
            tracing::warn!(
                "không gỡ được quy tắc {} khỏi cấu hình Antigravity: {e}",
                r.rule
            );
        }
    }
    Ok(Json(json!({})))
}

async fn remove_member(State(h): State<Arc<Hub>>, Path(id): Path<i64>) -> ApiResult {
    h.remove_member(id)?;
    Ok(Json(json!({"ok": true})))
}

/// Mở lại phiên cũ: agent Strix mở chạy tiếp phiên; agent cửa sổ nhận lời nhắn để vào lại.
async fn resume_agent(State(h): State<Arc<Hub>>, Path(id): Path<i64>) -> ApiResult {
    Ok(Json(json!({"ok": true, "rejoin_text": h.resume_agent(id)?})))
}

async fn replace_member(State(h): State<Arc<Hub>>, Path(id): Path<i64>) -> ApiResult {
    Ok(Json(json!({"invite_text": h.replacement_invite(id)?})))
}

async fn env(State(h): State<Arc<Hub>>, Path(code): Path<String>) -> ApiResult {
    Ok(Json(h.environment(&code)?))
}

/// Đọc lại git và PR ngay (nút làm mới).
async fn refresh_env(State(h): State<Arc<Hub>>, Path(code): Path<String>) -> ApiResult {
    let warning = crate::watch::refresh_room(&h, &crate::watch::Tools::find(), &code).await?;
    let mut env = h.environment(&code)?;
    env["warning"] = json!(warning);
    Ok(Json(env))
}

#[derive(Deserialize)]
struct LinkPr {
    /// Số PR (repo của phòng) hoặc link PR GitHub
    pr: String,
}

async fn link_pr(
    State(h): State<Arc<Hub>>,
    Path(code): Path<String>,
    Json(l): Json<LinkPr>,
) -> ApiResult {
    Ok(Json(json!({"linked": h.link_pr_user(&code, &l.pr)?})))
}

async fn files(State(h): State<Arc<Hub>>, Path(code): Path<String>) -> ApiResult {
    Ok(Json(json!(h.attachments(&code)?)))
}

#[derive(Deserialize)]
struct UploadFile {
    name: String,
    mime: Option<String>,
    data_base64: String,
}

async fn upload_file(
    State(h): State<Arc<Hub>>,
    Path(code): Path<String>,
    Json(f): Json<UploadFile>,
) -> ApiResult {
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(f.data_base64.trim())
        .map_err(|e| anyhow::anyhow!("dữ liệu file không hợp lệ: {e}"))?;
    let view = h.upload_user_file(&code, &f.name, f.mime.as_deref(), &bytes)?;
    Ok(Json(json!(view)))
}

/// Bỏ một file người dùng đã tải lên nhưng chưa gửi.
async fn delete_file(
    State(h): State<Arc<Hub>>,
    Path((code, id)): Path<(String, i64)>,
) -> ApiResult {
    h.delete_unsent_file(&code, id)?;
    Ok(Json(json!({"ok": true})))
}

/// Header cho nội dung do agent viết: không cho chạy cùng origin, không đoán loại.
pub const SANDBOX_CSP: &str = "sandbox allow-scripts; default-src 'none'; img-src data: blob:; style-src 'unsafe-inline'; script-src 'unsafe-inline'; font-src data:";

/// Header chỉ nhận ASCII (tên có dấu làm cả phản hồi thành lỗi 500): `filename` thay ký tự
/// lạ bằng `_`, `filename*` (RFC 6266) giữ tên thật dạng UTF-8 mã phần trăm.
fn content_disposition(name: &str) -> String {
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

async fn file_content(
    State(h): State<Arc<Hub>>,
    Path(id): Path<i64>,
) -> Result<Response, ApiError> {
    let (name, mime, bytes) = h.attachment_content(id)?;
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

async fn canvas(State(h): State<Arc<Hub>>, Path(code): Path<String>) -> ApiResult {
    Ok(Json(h.canvas(&code)?))
}

async fn canvas_file(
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
struct CanvasComment {
    page: String,
    file: String,
    selector: Option<String>,
    text: String,
    /// Vai nhận comment; mặc định Designer
    role: Option<String>,
}

async fn canvas_comment(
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

#[derive(Deserialize)]
struct LaunchAgent {
    provider: String,
    role: String,
    model: Option<String>,
    effort: Option<String>,
}

async fn launch_agent(
    State(h): State<Arc<Hub>>,
    Path(code): Path<String>,
    Json(a): Json<LaunchAgent>,
) -> ApiResult {
    let p = crate::agents::Provider::parse(&a.provider)?;
    let id = h.launch_agent(&code, p, &a.role, a.model.as_deref(), a.effort.as_deref())?;
    Ok(Json(json!({"id": id})))
}

/// Kết quả `/providers` được giữ chừng này: mở màn Connections hay thêm agent không chạy lại
/// `claude --version`, `agy --version`, `agy models` mỗi lần. Mỗi lần chạy `agy` có thể làm nó
/// tự mở tiến trình cập nhật nền, và tiến trình đó tạo cửa sổ nháy trên Windows.
const PROVIDERS_TTL: std::time::Duration = std::time::Duration::from_secs(10 * 60);

/// Một CLI đã đọc: (lúc đọc, đường dẫn đã chạy, kết quả). Khóa theo đường dẫn nên đổi
/// `STRIX_CLAUDE_CMD` / `STRIX_AGY_CMD` thì không dùng nhầm kết quả cũ.
type CachedCli = Option<(std::time::Instant, String, serde_json::Value)>;

/// Hai ô: Claude, Antigravity. Khóa chỉ giữ lúc đọc/ghi, không giữ lúc chạy lệnh.
static PROVIDERS_CACHE: std::sync::Mutex<[CachedCli; 2]> = std::sync::Mutex::new([None, None]);

#[derive(Deserialize)]
struct ProvidersQuery {
    /// `1` bỏ cache và chạy lại các lệnh (nút làm mới).
    #[serde(default)]
    refresh: u8,
}

/// Thông tin một CLI, dùng cache nếu còn mới. CLI chưa cài thì không có lệnh nào để chạy nên
/// tìm lại luôn (cài xong thấy ngay); đọc phiên bản hỏng thì không cache.
async fn provider_info(slot: usize, p: crate::agents::Provider, refresh: bool) -> serde_json::Value {
    let path = crate::agents::find_cli(p).map(|p| p.display().to_string());
    if !refresh && let Some(path) = &path {
        let hit = {
            let cache = PROVIDERS_CACHE.lock().unwrap_or_else(|e| e.into_inner());
            match &cache[slot] {
                Some((at, key, v)) if key == path && at.elapsed() < PROVIDERS_TTL => Some(v.clone()),
                _ => None,
            }
        };
        if let Some(mut v) = hit {
            // Trạng thái đăng nhập không lấy từ cache: người dùng có thể vừa đăng nhập/đăng xuất
            // ngoài app. Chỉ chạy `claude auth status`, không chạy lại `agy` (tránh cửa sổ nháy).
            if p == crate::agents::Provider::Claude {
                let auth = crate::agents::claude_auth(Some(std::path::PathBuf::from(path))).await;
                v["logged_in"] = json!(auth.as_ref().map(|a| a.logged_in));
                v["login_expires_at"] = json!(auth.and_then(|a| a.expires_at));
            }
            return v;
        }
    }
    let v = json!(crate::agents::cli_info(p).await);
    if let Some(path) = path
        && !v["version"].is_null()
    {
        let mut cache = PROVIDERS_CACHE.lock().unwrap_or_else(|e| e.into_inner());
        cache[slot] = Some((std::time::Instant::now(), path, v.clone()));
    }
    v
}

/// CLI của Claude và Antigravity trên máy: đường dẫn, phiên bản, model gợi ý.
async fn providers(Query(q): Query<ProvidersQuery>) -> ApiResult {
    use crate::agents::Provider;
    let refresh = q.refresh != 0;
    let (c, a) = tokio::join!(
        provider_info(0, Provider::Claude, refresh),
        provider_info(1, Provider::Antigravity, refresh)
    );
    Ok(Json(json!([c, a])))
}

async fn roles(State(h): State<Arc<Hub>>) -> ApiResult {
    Ok(Json(json!(h.roles()?)))
}

#[derive(Deserialize)]
struct NewRole {
    name: String,
    instructions: String,
}

async fn create_role(State(h): State<Arc<Hub>>, Json(r): Json<NewRole>) -> ApiResult {
    Ok(Json(
        json!({"id": h.create_role(&r.name, &r.instructions)?}),
    ))
}

async fn role_library(State(h): State<Arc<Hub>>) -> ApiResult {
    Ok(Json(json!(h.role_library()?)))
}

#[derive(Deserialize)]
struct FromLibrary {
    id: String,
}

async fn add_library_role(State(h): State<Arc<Hub>>, Json(r): Json<FromLibrary>) -> ApiResult {
    Ok(Json(json!({"id": h.add_library_role(&r.id)?})))
}

#[derive(Deserialize)]
struct RoleText {
    instructions: String,
}

async fn update_role(
    State(h): State<Arc<Hub>>,
    Path(id): Path<i64>,
    Json(r): Json<RoleText>,
) -> ApiResult {
    h.update_role(id, &r.instructions)?;
    Ok(Json(json!({"ok": true})))
}

async fn restart_agent(State(h): State<Arc<Hub>>, Path(id): Path<i64>) -> ApiResult {
    h.restart_agent(id)?;
    Ok(Json(json!({"ok": true})))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(flavor = "multi_thread")]
    async fn resume_route_returns_rejoin_text_for_window_agents() {
        let hub = Arc::new(Hub::new(crate::db::open_in_memory().unwrap(), "http://127.0.0.1:7777"));
        let room = hub.create_room("", "mở lại", None, "review").unwrap();
        let out = hub
            .join(crate::hub::JoinArgs {
                room: &room.code,
                app: "antigravity",
                label: None,
                model: None,
                folder: None,
                member_key: None,
            })
            .unwrap();
        let key = out.split("member_key = ").nth(1).unwrap().split_whitespace().next().unwrap().to_string();
        let id = hub.member(&key).unwrap().id;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, router(hub)).await.unwrap() });
        let body: serde_json::Value = tokio::task::spawn_blocking(move || {
            ureq::post(&format!("http://{addr}/members/{id}/resume"))
                .send_empty()
                .unwrap()
                .body_mut()
                .read_json()
                .unwrap()
        })
        .await
        .unwrap();
        let text = body["rejoin_text"].as_str().unwrap();
        assert!(text.contains(&key), "{text}");
        assert!(text.contains(&format!("/r/{}", room.code)), "{text}");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn upload_file_and_send_message_route_works() {
        let proj = tempfile::tempdir().unwrap();
        let hub = Arc::new(Hub::new(crate::db::open_in_memory().unwrap(), "http://127.0.0.1:7777"));
        let room = hub
            .create_room("", "upload", Some(proj.path().to_str().unwrap()), "review")
            .unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, router(hub)).await.unwrap() });
        let code = room.code.clone();
        let (uploaded, msgs): (serde_json::Value, serde_json::Value) =
            tokio::task::spawn_blocking(move || {
                // Lớn hơn giới hạn body mặc định 2 MB của axum.
                let b64 = base64::engine::general_purpose::STANDARD.encode(vec![7u8; 3 * 1024 * 1024]);
                let up: serde_json::Value = ureq::post(&format!("http://{addr}/rooms/{code}/files"))
                    .send_json(json!({ "name": "image", "mime": "image/png", "data_base64": b64 }))
                    .unwrap()
                    .body_mut()
                    .read_json()
                    .unwrap();
                let aid = up["id"].as_i64().unwrap();
                let _: serde_json::Value =
                    ureq::post(&format!("http://{addr}/rooms/{code}/messages"))
                        .send_json(json!({ "text": "Kèm ảnh", "attachment_ids": [aid] }))
                        .unwrap()
                        .body_mut()
                        .read_json()
                        .unwrap();
                let ms: serde_json::Value =
                    ureq::get(&format!("http://{addr}/rooms/{code}/messages?after=0"))
                        .call()
                        .unwrap()
                        .body_mut()
                        .read_json()
                        .unwrap();
                let spare: serde_json::Value =
                    ureq::post(&format!("http://{addr}/rooms/{code}/files"))
                        .send_json(json!({ "name": "bo.txt", "data_base64": "Ym8=" }))
                        .unwrap()
                        .body_mut()
                        .read_json()
                        .unwrap();
                ureq::delete(&format!("http://{addr}/rooms/{code}/files/{}", spare["id"]))
                    .call()
                    .unwrap();
                (up, ms)
            })
            .await
            .unwrap();
        assert_eq!(uploaded["name"], "image.png");
        let last = msgs.as_array().unwrap().last().unwrap();
        assert_eq!(last["body"], "Kèm ảnh");
        assert_eq!(last["attachments"][0]["name"], "image.png");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn file_content_serves_non_ascii_names() {
        let proj = tempfile::tempdir().unwrap();
        let hub = Arc::new(Hub::new(crate::db::open_in_memory().unwrap(), "http://127.0.0.1:7777"));
        let room = hub
            .create_room("", "tên file", Some(proj.path().to_str().unwrap()), "review")
            .unwrap();
        let files: Vec<(i64, String)> = ["Ảnh.png", "báo cáo.txt", "画像.png", "a\u{202f}b.png"]
            .iter()
            .map(|n| {
                let v = hub.upload_user_file(&room.code, n, None, b"noi dung").unwrap();
                (v.id, v.name)
            })
            .collect();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, router(hub)).await.unwrap() });
        tokio::task::spawn_blocking(move || {
            for (id, name) in files {
                let mut r = ureq::get(&format!("http://{addr}/files/{id}"))
                    .call()
                    .unwrap_or_else(|e| panic!("{name}: {e}"));
                let disposition = r.headers()["content-disposition"].to_str().unwrap().to_string();
                assert!(disposition.contains("filename*=UTF-8''"), "{name}: {disposition}");
                assert_eq!(r.body_mut().read_to_vec().unwrap(), b"noi dung", "{name}");
            }
        })
        .await
        .unwrap();
        assert_eq!(
            content_disposition("báo \"cáo\".txt"),
            "inline; filename=\"b_o _c_o_.txt\"; filename*=UTF-8''b%C3%A1o%20%22c%C3%A1o%22.txt"
        );
    }
}

