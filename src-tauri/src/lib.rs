//! Ứng dụng desktop Strix: chạy Hub trong cùng tiến trình và cho giao diện gọi
//! API của Hub qua lệnh Tauri.
//!
//! Hub từ chối mọi request có header `Origin` (từ trình duyệt), nên webview
//! không gọi thẳng HTTP; lệnh `api` ở đây gọi thay, kèm token cục bộ.
//! Artboard canvas được phục vụ qua giao thức riêng `strixcanvas`, mang header
//! CSP `sandbox` của Hub, để HTML do agent viết không chạy chung origin với app.

use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{Arc, Mutex, OnceLock},
    time::Duration,
};

use base64::Engine;
use serde::Serialize;
use serde_json::Value;
use tauri::{
    Emitter,
    http::{Response, StatusCode},
};
use tokio_util::sync::CancellationToken;

mod local_file;

/// Thông tin để gọi Hub: cổng và token.
struct HubConn {
    port: u16,
    token: String,
    data_dir: PathBuf,
}

static HUB: OnceLock<HubConn> = OnceLock::new();

fn hub() -> Result<&'static HubConn, String> {
    HUB.get().ok_or_else(|| "Hub chưa sẵn sàng".to_string())
}

fn agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(60)))
        .http_status_as_error(false)
        .build()
        .into()
}

/// Gọi API Hub, trả về (mã trạng thái, loại nội dung, byte).
fn call_raw(
    method: &str,
    path: &str,
    body: Option<&Value>,
) -> Result<(u16, String, Vec<u8>), String> {
    let h = hub()?;
    let url = format!("http://127.0.0.1:{}/api{path}", h.port);
    let auth = format!("Bearer {}", h.token);
    let a = agent();
    let res = match (method, body) {
        ("GET", _) => a.get(&url).header("Authorization", &auth).call(),
        ("DELETE", _) => a.delete(&url).header("Authorization", &auth).call(),
        (_, Some(b)) => a.post(&url).header("Authorization", &auth).send_json(b),
        (_, None) => a.post(&url).header("Authorization", &auth).send_empty(),
    }
    .map_err(|e| format!("không gọi được Hub: {e}"))?;
    let status = res.status().as_u16();
    let ctype = res
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("application/octet-stream")
        .to_string();
    let bytes = res
        .into_body()
        .with_config()
        .limit(64 * 1024 * 1024)
        .read_to_vec()
        .map_err(|e| e.to_string())?;
    Ok((status, ctype, bytes))
}

/// Gọi API JSON của Hub. Lỗi của Hub (`{"error": ...}`) trả về thành chuỗi lỗi.
#[tauri::command]
async fn api(method: String, path: String, body: Option<Value>) -> Result<Value, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let (status, _, bytes) = call_raw(&method, &path, body.as_ref())?;
        let v: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
        if status >= 400 {
            return Err(v["error"].as_str().unwrap_or("Hub trả lỗi").to_string());
        }
        Ok(v)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[derive(Serialize)]
struct DataFile {
    mime: String,
    /// Nội dung dạng chữ, nếu là văn bản.
    text: Option<String>,
    /// `data:` URL, nếu là ảnh hay file nhị phân.
    data_url: Option<String>,
}

/// Lấy nội dung một file (đính kèm) từ Hub để hiển thị.
#[tauri::command]
async fn api_file(path: String) -> Result<DataFile, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let (status, mime, bytes) = call_raw("GET", &path, None)?;
        if status >= 400 {
            let v: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
            return Err(v["error"].as_str().unwrap_or("Hub trả lỗi").to_string());
        }
        let is_text = mime.starts_with("text/") || mime.starts_with("application/json");
        Ok(if is_text {
            DataFile {
                mime,
                text: Some(String::from_utf8_lossy(&bytes).into_owned()),
                data_url: None,
            }
        } else {
            let b64 = base64::engine::general_purpose::STANDARD.encode(&bytes);
            let base = mime
                .split(';')
                .next()
                .unwrap_or("application/octet-stream")
                .to_string();
            DataFile {
                data_url: Some(format!("data:{base};base64,{b64}")),
                mime,
                text: None,
            }
        })
    })
    .await
    .map_err(|e| e.to_string())?
}

#[derive(Serialize)]
struct SetupInfo {
    mcp_url: String,
    claude_command: String,
    antigravity_command: String,
    antigravity_json: String,
    codex_toml: String,
    data_dir: String,
}

/// Lệnh và cấu hình để nối Claude Code và Antigravity với Hub (màn Connections).
/// Đọc một file trên máy để hiển thị trong app (file chip trong Chat). Chỉ đọc, không bao giờ
/// mở file bằng chương trình của hệ điều hành (xem `local_file`).
#[tauri::command]
async fn read_local_file(path: String) -> Result<local_file::LocalFile, String> {
    tauri::async_runtime::spawn_blocking(move || local_file::read_local_file(&path))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
fn setup_info() -> Result<SetupInfo, String> {
    let h = hub()?;
    let s = strix::connect_snippets(&h.token, h.port);
    Ok(SetupInfo {
        mcp_url: format!("http://127.0.0.1:{}/mcp", h.port),
        claude_command: s.claude_command,
        antigravity_command: s.antigravity_command,
        antigravity_json: s.antigravity_json,
        codex_toml: s.codex_toml,
        data_dir: h.data_dir.display().to_string(),
    })
}

/// Người dùng bấm nút ở màn Connections: chạy `claude mcp add` để khai báo máy chủ
/// strix cho Claude Code của họ. Cố ý không có route `/api` cho việc này.
#[tauri::command]
async fn connect_claude_code() -> Result<(), String> {
    let h = hub()?;
    let program = strix::agents::find_cli(strix::agents::Provider::Claude)
        .ok_or("không tìm thấy lệnh claude; hãy cài Claude Code rồi thử lại")?;
    strix::claude_mcp::register(&program, &h.token, h.port)
        .await
        .map_err(|e| format!("{e:#}"))
}

static LOGIN_SESSIONS: OnceLock<Mutex<HashMap<String, Arc<strix::login::LoginSession>>>> =
    OnceLock::new();

fn login_sessions() -> &'static Mutex<HashMap<String, Arc<strix::login::LoginSession>>> {
    LOGIN_SESSIONS.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Phiên đăng nhập đang khởi động (đang lấy mốc trạng thái, chưa vào bảng) của mỗi provider.
/// `cancel_login` hay một lần Sign in mới xoá/ghi đè mục này; khởi động xong mà mục không còn
/// đúng `session` thì phiên vừa tạo bị huỷ ngay.
static LOGIN_PENDING: OnceLock<Mutex<HashMap<String, u64>>> = OnceLock::new();

fn login_pending() -> &'static Mutex<HashMap<String, u64>> {
    LOGIN_PENDING.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Gỡ phiên `id` của `key` khỏi bảng nếu đúng là phiên đó. Giá trị bị gỡ được trả
/// ra để bên gọi thả (Drop → cancel) SAU khi đã nhả khoá, tránh deadlock vì
/// callback sự kiện cũng khoá bảng này.
fn take_login_if(key: &str, id: u64) -> Option<Arc<strix::login::LoginSession>> {
    let mut map = login_sessions().lock().ok()?;
    if map.get(key).is_some_and(|s| s.id() == id) {
        map.remove(key)
    } else {
        None
    }
}

/// Người dùng bấm Sign in / Reconnect ở màn Connections: chạy CLI của provider
/// qua ConPTY / pseudo-terminal ngay trong ứng dụng và phát sự kiện `login-event`.
/// `session` do giao diện sinh để khớp các sự kiện đến trước khi lệnh này trả về.
/// Không bao giờ gọi `strix::login::start_login` hay `cancel()` khi đang giữ khoá bảng.
#[tauri::command]
async fn start_login(app: tauri::AppHandle, provider: String, session: u64) -> Result<(), String> {
    let prov = strix::agents::Provider::parse(&provider).map_err(|e| format!("{e:#}"))?;
    let key = prov.app().to_string();

    // Huỷ phiên cũ của provider này: gỡ khỏi bảng trong khoá, huỷ ngoài khoá
    // (cancel phát Done đồng bộ → callback khoá lại bảng).
    let prev = login_sessions().lock().ok().and_then(|mut m| m.remove(&key));
    if let Some(prev) = prev {
        prev.cancel();
    }

    if let Ok(mut p) = login_pending().lock() {
        p.insert(key.clone(), session);
    }
    let app_handle = app.clone();
    let cb_key = key.clone();
    // `start_login` có thể chặn vài giây (lấy mốc `claude auth status` trước khi chạy CLI).
    let started = tauri::async_runtime::spawn_blocking(move || {
        strix::login::start_login(prov, session, move |ev| {
            let done = matches!(ev, strix::login::LoginEvent::Done { .. });
            let _ = app_handle.emit("login-event", &ev);
            if done {
                // Chỉ gỡ đúng phiên này; thả ngoài khoá.
                drop(take_login_if(&cb_key, session));
            }
        })
    })
    .await;
    // Người dùng bấm Cancel hay Sign in lần nữa trong lúc khởi động: bỏ phiên này.
    let still_wanted = login_pending()
        .lock()
        .map(|mut p| {
            let wanted = p.get(&key) == Some(&session);
            if wanted {
                p.remove(&key);
            }
            wanted
        })
        .unwrap_or(true);
    let login = Arc::new(
        started
            .map_err(|e| format!("{e}"))?
            .map_err(|e| format!("{e:#}"))?,
    );
    if !still_wanted {
        login.cancel();
        return Ok(());
    }

    // Hai lần Sign in chồng nhau có thể để lại phiên khác trong bảng: huỷ ngoài khoá.
    let replaced = login_sessions()
        .lock()
        .ok()
        .and_then(|mut map| map.insert(key.clone(), login));
    if let Some(prev) = replaced {
        prev.cancel();
    }
    // Done có thể đã chạy trước khi insert: lúc đó callback không thấy gì để gỡ.
    let finished = login_sessions()
        .lock()
        .ok()
        .and_then(|m| m.get(&key).map(|s| s.id() == session && s.is_finished()))
        .unwrap_or(false);
    if finished {
        drop(take_login_if(&key, session));
    }
    Ok(())
}

/// Gửi phím/dữ liệu người dùng nhập vào phiên đăng nhập PTY đang chạy.
#[tauri::command]
async fn send_login_input(provider: String, input: String) -> Result<(), String> {
    let prov = strix::agents::Provider::parse(&provider).map_err(|e| format!("{e:#}"))?;
    let key = prov.app().to_string();
    let session = {
        let map = login_sessions()
            .lock()
            .map_err(|_| "không khoá được phiên đăng nhập".to_string())?;
        map.get(&key)
            .cloned()
            .ok_or_else(|| "không có phiên đăng nhập nào đang chạy".to_string())?
    };
    session.send_input(&input).map_err(|e| format!("{e:#}"))
}

/// Huỷ phiên đăng nhập PTY đang chạy cho `provider`.
#[tauri::command]
async fn cancel_login(provider: String) -> Result<(), String> {
    let prov = strix::agents::Provider::parse(&provider).map_err(|e| format!("{e:#}"))?;
    let key = prov.app().to_string();
    // Phiên còn đang khởi động: xoá mục chờ để `start_login` huỷ nó khi khởi động xong.
    if let Ok(mut p) = login_pending().lock() {
        p.remove(&key);
    }
    let prev = login_sessions().lock().ok().and_then(|mut m| m.remove(&key));
    if let Some(session) = prev {
        session.cancel();
    }
    Ok(())
}

/// Chạy Hub trong luồng riêng. Nếu cổng đã có Hub khác (ví dụ `strix serve`
/// đang chạy), app dùng luôn Hub đó: cùng thư mục dữ liệu nên cùng token.
fn start_hub(ct: CancellationToken) -> anyhow::Result<()> {
    let data_dir = strix::data_dir();
    std::fs::create_dir_all(&data_dir)?;
    let token = strix::auth::load_or_create_token(&data_dir)?;
    let port = strix::port();
    let _ = HUB.set(HubConn {
        port,
        token,
        data_dir: data_dir.clone(),
    });
    std::thread::Builder::new()
        .name("strix-hub".into())
        .spawn(move || {
            let rt = match tokio::runtime::Runtime::new() {
                Ok(rt) => rt,
                Err(e) => {
                    tracing::error!("không tạo được runtime cho Hub: {e}");
                    return;
                }
            };
            if let Err(e) = rt.block_on(strix::serve(data_dir, port, ct)) {
                tracing::warn!(
                    "Hub trong app không chạy ({e}); dùng Hub đang chạy ở cổng {port} nếu có"
                );
            }
        })?;
    Ok(())
}

/// Script đo cỡ nội dung artboard: sau khi tải xong gửi `{strixSize: {w, h}}` lên cửa sổ cha (lúc 150 ms và 1,2 s để bắt nội dung dựng muộn).
/// Canvas dùng nó để hiện đủ thiết kế khi agent không khai báo `strix:size`.
/// Script cũng chuyển pinch/Ctrl+lăn và Ctrl +/-/0 trong iframe lên cửa sổ cha để canvas zoom.
const SIZE_PROBE: &str = "<script id=\"strix-probe\">(function(){function live(){var s=document.scripts,i;for(i=0;i<s.length;i++){if(s[i].id!=='strix-probe')return true;}return !!document.querySelector('[onclick],[onchange],[oninput],[onsubmit],[onkeydown],[onpointerdown],[onmousedown]');}function send(){var d=document.documentElement,b=document.body;parent.postMessage({strixSize:{live:live(),w:Math.max(d.scrollWidth,b?b.scrollWidth:0),h:Math.max(d.scrollHeight,b?b.scrollHeight:0)}},'*');}addEventListener('load',function(){setTimeout(send,150);setTimeout(send,1200);});\naddEventListener('wheel',function(e){if(!(e.ctrlKey||e.metaKey))return;e.preventDefault();\nparent.postMessage({strixWheel:{dy:e.deltaY,x:e.clientX,y:e.clientY}},'*');},{passive:false});\naddEventListener('keydown',function(e){if(e.key==='Escape'){parent.postMessage({strixKey:'Escape'},'*');return;}if(!(e.ctrlKey||e.metaKey)||e.altKey)return;var k=e.key;\nif(k==='='||k==='+'||k==='-'||k==='_'||k==='0'){e.preventDefault();parent.postMessage({strixKey:k},'*');}});})();</script>";

/// Chèn script đo trước `</body>` cuối cùng (không có thì nối vào cuối file).
fn with_size_probe(mut html: Vec<u8>) -> Vec<u8> {
    let at = html
        .windows(7)
        .rposition(|w| w.eq_ignore_ascii_case(b"</body>"))
        .unwrap_or(html.len());
    html.splice(at..at, SIZE_PROBE.bytes());
    html
}

/// Trả artboard canvas: `strixcanvas://localhost/<mã phòng>/<page>/<file>`.
fn canvas_response(path: &str) -> Response<Vec<u8>> {
    let parts: Vec<&str> = path.trim_start_matches('/').splitn(3, '/').collect();
    let error = |code: StatusCode, msg: &str| {
        Response::builder()
            .status(code)
            .header("Content-Type", "text/plain; charset=utf-8")
            .body(msg.as_bytes().to_vec())
            .expect("response")
    };
    if parts.len() != 3 {
        return error(StatusCode::NOT_FOUND, "không có artboard");
    }
    let api_path = format!("/rooms/{}/canvas/{}/{}", parts[0], parts[1], parts[2]);
    match call_raw("GET", &api_path, None) {
        Ok((200, ctype, bytes)) => {
            let bytes = if ctype.to_ascii_lowercase().starts_with("text/html") {
                with_size_probe(bytes)
            } else {
                bytes
            };
            Response::builder()
                .status(StatusCode::OK)
                .header("Content-Type", ctype)
                .header("Content-Security-Policy", strix::api::SANDBOX_CSP)
                .header("X-Content-Type-Options", "nosniff")
                .header("Cache-Control", "no-store")
                .body(bytes)
                .expect("response")
        }
        Ok((_, _, bytes)) => error(StatusCode::NOT_FOUND, &String::from_utf8_lossy(&bytes)),
        Err(e) => error(StatusCode::BAD_GATEWAY, &e),
    }
}

/// wry tắt `IsPinchZoomEnabled` của WebView2 khi zoom bằng phím tắt bị tắt (mặc định của Tauri). Khi
/// đó WebView2 bỏ luôn cử chỉ chụm hai ngón trên touchpad, trang không nhận được sự kiện nào. Bật lại
/// để trang nhận pinch dưới dạng wheel + Ctrl như Chrome; giao diện tự `preventDefault` nên cả trang
/// không bị phóng to (xem `src/main.tsx` và canvas). Zoom trang bằng Ctrl +/-/lăn vẫn tắt.
#[cfg(windows)]
fn enable_pinch_events(app: &tauri::AppHandle) {
    use tauri::Manager;
    use webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2Settings5;
    use windows::core::Interface;
    let Some(window) = app.get_webview_window("main") else {
        return;
    };
    let done = window.with_webview(|webview| unsafe {
        let Ok(core) = webview.controller().CoreWebView2() else {
            return;
        };
        let Ok(settings) = core.Settings() else {
            return;
        };
        if let Ok(settings5) = settings.cast::<ICoreWebView2Settings5>() {
            let _ = settings5.SetIsPinchZoomEnabled(true);
        }
    });
    if let Err(e) = done {
        tracing::warn!("không bật được pinch của webview: {e}");
    }
}

/// Bộ chạy ứng dụng.
pub fn run() {
    let _ = tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()),
        )
        .try_init();
    let ct = CancellationToken::new();
    if let Err(e) = start_hub(ct.clone()) {
        tracing::error!("không khởi động được Hub: {e}");
    }
    let shutdown = Arc::new(ct);
    let app = tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .register_asynchronous_uri_scheme_protocol("strixcanvas", |_ctx, request, responder| {
            let path = urlencoding_decode(request.uri().path());
            std::thread::spawn(move || responder.respond(canvas_response(&path)));
        })
        .invoke_handler(tauri::generate_handler![
            api,
            api_file,
            setup_info,
            connect_claude_code,
            start_login,
            send_login_input,
            cancel_login,
            read_local_file
        ])
        .setup(|_app| {
            #[cfg(windows)]
            enable_pinch_events(_app.handle());
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("không mở được cửa sổ Strix");
    let stop = shutdown.clone();
    app.run(move |_, event| {
        if let tauri::RunEvent::Exit = event {
            stop.cancel();
            // Rút hết phiên ra khỏi bảng rồi mới thả (Drop → cancel → callback
            // khoá bảng) để không deadlock.
            let sessions: Vec<_> = login_sessions()
                .lock()
                .map(|mut m| m.drain().map(|(_, v)| v).collect())
                .unwrap_or_default();
            for session in sessions {
                session.cancel();
            }
        }
    });
}

/// Giải mã `%xx` trong đường dẫn (tên page hay file có dấu cách, chữ có dấu).
fn urlencoding_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let Some(b) = std::str::from_utf8(&bytes[i + 1..i + 3])
                .ok()
                .and_then(|h| u8::from_str_radix(h, 16).ok())
        {
            out.push(b);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_percent_paths() {
        assert_eq!(
            urlencoding_decode("/k7q2/check%20out/M%C3%A0n.html"),
            "/k7q2/check out/Màn.html"
        );
        assert_eq!(urlencoding_decode("/a%2"), "/a%2");
    }

    /// Tauri mặc định tự bắt kéo-thả, khi đó webview trên Windows không nhận sự kiện HTML5 nên
    /// thả file vào chat không có tác dụng.
    #[test]
    fn html5_drag_drop_is_enabled() {
        let conf: serde_json::Value =
            serde_json::from_str(include_str!("../tauri.conf.json")).unwrap();
        assert_eq!(conf["app"]["windows"][0]["dragDropEnabled"], false);
    }

    /// CSP của app phải cho nhúng artboard, nếu không bản cài đặt chỉ hiện khung bị chặn
    /// (`tauri dev` không áp CSP này nên không lộ lỗi).
    #[test]
    fn csp_allows_canvas_frames() {
        let conf: serde_json::Value =
            serde_json::from_str(include_str!("../tauri.conf.json")).unwrap();
        let csp = conf["app"]["security"]["csp"].as_str().unwrap();
        let frame_src = csp
            .split(';')
            .find_map(|d| d.trim().strip_prefix("frame-src "))
            .unwrap();
        let sources: Vec<&str> = frame_src.split_whitespace().collect();
        // Windows dùng dạng http://<giao thức>.localhost, macOS và Linux dùng <giao thức>:.
        assert!(sources.contains(&"http://strixcanvas.localhost"));
        assert!(sources.contains(&"strixcanvas:"));
    }
}
