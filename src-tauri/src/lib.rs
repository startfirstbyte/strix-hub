//! Strix desktop application: run the Hub in the same process and for the call interface
//! The Hub's API is through Tauri's command.
//!
//! The hub rejects all requests with the `Origin` header, so webview
//! not call HTTP directly; the `api` command here calls instead, with local tokens.
//! Artboard canvas is served via `strixcanvas` protocol, carrying a header.
//! Hub's CSP `sandbox`, so that the HTML written by the agent does not run in common origin with the app.

use std::{
    sync::{Arc, LazyLock, OnceLock},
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
mod login_sessions;

/// Hub call information: port and token.
struct HubConn {
    port: u16,
    token: String,
}

static HUB: OnceLock<HubConn> = OnceLock::new();

fn hub() -> Result<&'static HubConn, String> {
    HUB.get().ok_or_else(|| "The Hub is not ready".to_string())
}

fn agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(60)))
        .http_status_as_error(false)
        .build()
        .into()
}

/// Call the API Hub, return (power status, content type, byte).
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
    .map_err(|e| format!("Could not reach the Hub: {e}"))?;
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

/// Call the Hub's JSON API. The error of the Hub (`{"error": ...}`) returns to the error string.
#[tauri::command]
async fn api(method: String, path: String, body: Option<Value>) -> Result<Value, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let (status, _, bytes) = call_raw(&method, &path, body.as_ref())?;
        let v: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
        if status >= 400 {
            return Err(v["error"]
                .as_str()
                .unwrap_or("The Hub returned an error")
                .to_string());
        }
        Ok(v)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[derive(Serialize)]
struct DataFile {
    mime: String,
    /// The content is in the form of text, if any.
    text: Option<String>,
    /// `data:` URL, if it's a picture or a binary file.
    data_url: Option<String>,
}

/// Take the contents of a file (attachment) from the Hub to display.
#[tauri::command]
async fn api_file(path: String) -> Result<DataFile, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let (status, mime, bytes) = call_raw("GET", &path, None)?;
        if status >= 400 {
            let v: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
            return Err(v["error"]
                .as_str()
                .unwrap_or("The Hub returned an error")
                .to_string());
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

/// Read a file on the machine to be displayed in the app.
/// Open the file with the operating system program (see `local_file`).
#[tauri::command]
async fn read_local_file(path: String) -> Result<local_file::LocalFile, String> {
    tauri::async_runtime::spawn_blocking(move || local_file::read_local_file(&path))
        .await
        .map_err(|e| e.to_string())?
}

static LOGIN_SESSIONS: LazyLock<login_sessions::LoginSessions<Arc<strix::login::LoginSession>>> =
    LazyLock::new(login_sessions::LoginSessions::new);

/// Start the provider CLI. The UI supplies `session` to identify its events.
#[tauri::command]
async fn start_login(app: tauri::AppHandle, provider: String, session: u64) -> Result<(), String> {
    let prov = strix::agents::Provider::parse(&provider).map_err(|e| format!("{e:#}"))?;
    let key = prov.app();
    // Keep backend attempt identity independent of the session number supplied by the UI.
    let attempt = Arc::new(());
    if let Some(prev) = LOGIN_SESSIONS.begin(key, Arc::clone(&attempt)) {
        // Cancellation can call the Done callback synchronously.
        prev.cancel();
    }

    let callback_attempt = Arc::clone(&attempt);
    let started = tauri::async_runtime::spawn_blocking(move || {
        strix::login::start_login(prov, session, move |ev| {
            if matches!(ev, strix::login::LoginEvent::Done { .. }) {
                drop(LOGIN_SESSIONS.finish(key, &callback_attempt));
            }
            let _ = app.emit("login-event", &ev);
        })
    })
    .await
    .map_err(|e| e.to_string())
    .and_then(|result| result.map_err(|e| format!("{e:#}")));
    match started {
        Ok(login) => {
            if let Err(stale) = LOGIN_SESSIONS.install(key, &attempt, Arc::new(login)) {
                stale.cancel();
            }
            Ok(())
        }
        Err(error) => {
            drop(LOGIN_SESSIONS.finish(key, &attempt));
            Err(error)
        }
    }
}

/// Send the user input key/data to the PTY login session running.
#[tauri::command]
async fn send_login_input(provider: String, input: String) -> Result<(), String> {
    let prov = strix::agents::Provider::parse(&provider).map_err(|e| format!("{e:#}"))?;
    let session = LOGIN_SESSIONS
        .active(prov.app())
        .ok_or_else(|| "No sign-in session is active".to_string())?;
    session.send_input(&input).map_err(|e| format!("{e:#}"))
}

/// The PTY log-in session is running for `provider`.
#[tauri::command]
async fn cancel_login(provider: String) -> Result<(), String> {
    let prov = strix::agents::Provider::parse(&provider).map_err(|e| format!("{e:#}"))?;
    if let Some(session) = LOGIN_SESSIONS.cancel(prov.app()) {
        session.cancel();
    }
    Ok(())
}

/// Run the Hub in private stream. If the port already has another Hub (e.g. `strix serve`
/// It's the same data folder, the same token.
fn start_hub(ct: CancellationToken) -> anyhow::Result<()> {
    let data_dir = strix::data_dir();
    std::fs::create_dir_all(&data_dir)?;
    let token = strix::auth::load_or_create_token(&data_dir)?;
    let port = strix::port();
    let _ = HUB.set(HubConn {
        port,
        token,
    });
    std::thread::Builder::new()
        .name("strix-hub".into())
        .spawn(move || {
            let rt = match tokio::runtime::Runtime::new() {
                Ok(rt) => rt,
                Err(e) => {
                    tracing::error!("Could not create the Hub runtime: {e}");
                    return;
                }
            };
            if let Err(e) = rt.block_on(strix::serve(data_dir, port, ct)) {
                tracing::warn!(
                    "Could not start the embedded Hub ({e}). Using an existing Hub on port {port} if available"
                );
            }
        })?;
    Ok(())
}

/// The script measures the size of the artboard content: after the upload is complete sends `{strixSize: {w, h}}` to the parent window (during 150 ms and 1.2 s to capture the late build content).
/// Canvas uses it to show enough design when the agent doesn't declare `strix:size`.
/// The script also moves the pinch/Ctrl+wheel and Ctrl+/-/0 in the iframe to the parent window for canvas zoom.
const SIZE_PROBE: &str = "<script id=\"strix-probe\">(function(){function live(){var s=document.scripts,i;for(i=0;i<s.length;i++){if(s[i].id!=='strix-probe')return true;}return !!document.querySelector('[onclick],[onchange],[oninput],[onsubmit],[onkeydown],[onpointerdown],[onmousedown]');}function send(){var d=document.documentElement,b=document.body;parent.postMessage({strixSize:{live:live(),w:Math.max(d.scrollWidth,b?b.scrollWidth:0),h:Math.max(d.scrollHeight,b?b.scrollHeight:0)}},'*');}addEventListener('load',function(){setTimeout(send,150);setTimeout(send,1200);});\naddEventListener('wheel',function(e){if(!(e.ctrlKey||e.metaKey))return;e.preventDefault();\nparent.postMessage({strixWheel:{dy:e.deltaY,x:e.clientX,y:e.clientY}},'*');},{passive:false});\naddEventListener('keydown',function(e){if(e.key==='Escape'){parent.postMessage({strixKey:'Escape'},'*');return;}if(!(e.ctrlKey||e.metaKey)||e.altKey)return;var k=e.key;\nif(k==='='||k==='+'||k==='-'||k==='_'||k==='0'){e.preventDefault();parent.postMessage({strixKey:k},'*');}});})();</script>";

/// Insert the measured script before the last `</body>` (not connected to the end of the file).
fn with_size_probe(mut html: Vec<u8>) -> Vec<u8> {
    let at = html
        .windows(7)
        .rposition(|w| w.eq_ignore_ascii_case(b"</body>"))
        .unwrap_or(html.len());
    html.splice(at..at, SIZE_PROBE.bytes());
    html
}

/// Serve a canvas artboard at `strixcanvas://localhost/<room code>/<page>/<file>`.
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
        return error(StatusCode::NOT_FOUND, "Artboard does not exist");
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

/// wry turns off WebView2's `IsPinchZoomEnabled` when zooming by shortcut is turned off (Tauri's default). When
/// That WebView2 left the two-fingered gesture on the touchpad, the page didn't receive any events.
/// For pages to receive pinch as a wheel + Ctrl like Chrome; the interface itself `preventDefault` should be the entire page.
/// No magnification (see `src/main.tsx` and canvas). Zoom the page with Ctrl +/-/roll still off.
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
        tracing::warn!("Could not enable pinch gestures in the webview: {e}");
    }
}

/// Running the app.
pub fn run() {
    let _ = tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()),
        )
        .try_init();
    let ct = CancellationToken::new();
    if let Err(e) = start_hub(ct.clone()) {
        tracing::error!("Could not start the Hub: {e}");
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
        .expect("Could not open the Strix window");
    let stop = shutdown.clone();
    app.run(move |_, event| {
        if let tauri::RunEvent::Exit = event {
            stop.cancel();
            // Clear pending attempts and release the lock before canceling their PTYs.
            for session in LOGIN_SESSIONS.drain() {
                session.cancel();
            }
        }
    });
}

/// Decode `%xx` in the path (page or file name marked, letter marked).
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

    /// Tauri is default to self-pull and drop, so webview on Windows doesn't accept HTML5 events so
    /// Releasing files into the chat doesn't work.
    #[test]
    fn html5_drag_drop_is_enabled() {
        let conf: serde_json::Value =
            serde_json::from_str(include_str!("../tauri.conf.json")).unwrap();
        assert_eq!(conf["app"]["windows"][0]["dragDropEnabled"], false);
    }

    /// The CSP of the app must embed the artboard, otherwise the installation shows the blocked frame
    /// (`tauri dev` doesn't press this CSP so it doesn't reveal a fault).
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
        // Windows uses the http://<format>.localhost, macOS and Linux use the <format>:
        assert!(sources.contains(&"http://strixcanvas.localhost"));
        assert!(sources.contains(&"strixcanvas:"));
    }
}
