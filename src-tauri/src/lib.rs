//! Strix desktop application: run the Hub in the same process and for the call interface
//! The Hub's API is through Tauri's command.
//!
//! The hub rejects all requests with the `Origin` header, so webview
//! not call HTTP directly; the `api` command here calls instead, with local tokens.
//! Artboard canvas is served via `strixcanvas` protocol, carrying a header.
//! Hub's CSP `sandbox`, so that the HTML written by the agent does not run in common origin with the app.

use std::{
    sync::{Arc, LazyLock, OnceLock},
    thread::JoinHandle,
    time::{Duration, Instant},
};

use base64::Engine;
use serde::Serialize;
use serde_json::Value;
use tauri::Emitter;
use tokio_util::sync::CancellationToken;

mod canvas_protocol;
mod error;
mod local_file;
mod login_sessions;
mod ui_log;

use error::CommandError;

/// Hub call information: port and token.
struct HubConn {
    port: u16,
    token: String,
    /// Kept in memory only; the Hub requires it to enable Full access.
    owner_key: String,
}

static HUB: OnceLock<HubConn> = OnceLock::new();

fn hub() -> Result<&'static HubConn, CommandError> {
    HUB.get().ok_or(CommandError::HubNotReady)
}

static AGENT: LazyLock<ureq::Agent> = LazyLock::new(|| {
    ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(60)))
        .http_status_as_error(false)
        .build()
        .into()
});

/// Call the API Hub, return (power status, content type, byte).
fn call_raw(
    method: &str,
    path: &str,
    body: Option<&Value>,
) -> Result<(u16, String, Vec<u8>), CommandError> {
    let h = hub()?;
    let url = format!("http://127.0.0.1:{}/api{path}", h.port);
    let auth = format!("Bearer {}", h.token);
    let res = match (method, body) {
        ("GET", _) => AGENT.get(&url).header("Authorization", &auth).call(),
        ("DELETE", _) => AGENT
            .delete(&url)
            .header("Authorization", &auth)
            .header("X-Strix-Owner", &h.owner_key)
            .call(),
        (method, body) => {
            let mut post = AGENT
                .post(&url)
                .header("Authorization", &auth)
                .header("X-Strix-Owner", &h.owner_key);
            // Two attempts can each spend 60 seconds on credentials and 60 on startup.
            if method == "POST"
                && path
                    .strip_prefix("/mcp-servers/")
                    .and_then(|rest| rest.strip_suffix("/test"))
                    .is_some_and(|id| id.parse::<i64>().is_ok())
            {
                post = post
                    .config()
                    .timeout_global(Some(Duration::from_secs(250)))
                    .build();
            }
            match body {
                Some(b) => post.send_json(b),
                None => post.send_empty(),
            }
        }
    }
    .map_err(CommandError::HubUnreachable)?;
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
        .map_err(CommandError::HubResponseRead)?;
    Ok((status, ctype, bytes))
}

/// Call the Hub's JSON API. The error of the Hub (`{"error": ...}`) returns to the error string.
#[tauri::command]
async fn api(method: String, path: String, body: Option<Value>) -> Result<Value, CommandError> {
    tauri::async_runtime::spawn_blocking(move || {
        let (status, _, bytes) = call_raw(&method, &path, body.as_ref())?;
        if status >= 400 {
            return Err(CommandError::from_hub_error_body(&bytes));
        }
        let v: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
        Ok(v)
    })
    .await?
}

#[derive(Serialize)]
struct DataFile {
    mime: String,
    /// The content is in the form of text, if any.
    text: Option<String>,
    /// `data:` URL, if it's a picture or a binary file.
    data_url: Option<String>,
    /// Hash of the bytes returned here. The file can differ from the one that was attached.
    sha256: String,
}

fn data_file(mime: String, bytes: &[u8]) -> DataFile {
    let sha256 = strix::files::sha256_bytes(bytes);
    if mime.starts_with("text/") || mime.starts_with("application/json") {
        return DataFile {
            mime,
            text: Some(String::from_utf8_lossy(bytes).into_owned()),
            data_url: None,
            sha256,
        };
    }
    let b64 = base64::engine::general_purpose::STANDARD.encode(bytes);
    let base = mime
        .split(';')
        .next()
        .unwrap_or("application/octet-stream")
        .to_string();
    DataFile {
        data_url: Some(format!("data:{base};base64,{b64}")),
        mime,
        text: None,
        sha256,
    }
}

/// Take the contents of a file (attachment) from the Hub to display.
#[tauri::command]
async fn api_file(path: String) -> Result<DataFile, CommandError> {
    tauri::async_runtime::spawn_blocking(move || {
        let (status, mime, bytes) = call_raw("GET", &path, None)?;
        if status >= 400 {
            return Err(CommandError::from_hub_error_body(&bytes));
        }
        Ok(data_file(mime, &bytes))
    })
    .await?
}

/// Read a file on the machine to be displayed in the app.
/// Open the file with the operating system program (see `local_file`).
#[tauri::command]
async fn read_local_file(path: String) -> Result<local_file::LocalFile, CommandError> {
    tauri::async_runtime::spawn_blocking(move || {
        local_file::read_local_file(&path).map_err(CommandError::from)
    })
    .await?
}

static LOGIN_SESSIONS: LazyLock<login_sessions::LoginSessions<Arc<strix::login::LoginSession>>> =
    LazyLock::new(login_sessions::LoginSessions::new);

/// Start the provider CLI. The UI supplies `session` to identify its events.
#[tauri::command]
async fn start_login(
    app: tauri::AppHandle,
    provider: String,
    session: u64,
) -> Result<(), CommandError> {
    let prov = strix::agents::Provider::parse(&provider).map_err(CommandError::Login)?;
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
            if app.emit("login-event", &ev).is_err() {
                // A serialization error can contain provider output.
                tracing::warn!(
                    provider = prov.app(),
                    "Could not emit desktop sign-in event"
                );
            }
        })
    })
    .await
    .map_err(CommandError::TaskJoin)
    .and_then(|result| result.map_err(CommandError::Login));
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
async fn send_login_input(provider: String, input: String) -> Result<(), CommandError> {
    let prov = strix::agents::Provider::parse(&provider).map_err(CommandError::Login)?;
    let session = LOGIN_SESSIONS
        .active(prov.app())
        .ok_or(CommandError::NoActiveLoginSession)?;
    session.send_input(&input).map_err(CommandError::Login)
}

/// The PTY log-in session is running for `provider`.
#[tauri::command]
async fn cancel_login(provider: String) -> Result<(), CommandError> {
    let prov = strix::agents::Provider::parse(&provider).map_err(CommandError::Login)?;
    if let Some(session) = LOGIN_SESSIONS.cancel(prov.app()) {
        session.cancel();
    }
    Ok(())
}

/// Run the Hub in private stream. If the port already has another Hub (e.g. `strix serve`
/// It's the same data folder, the same token.
fn start_hub(ct: CancellationToken) -> anyhow::Result<JoinHandle<()>> {
    let data_dir = strix::data_dir();
    std::fs::create_dir_all(&data_dir)?;
    let token = strix::auth::load_or_create_token(&data_dir)?;
    let port = strix::port();
    let owner_key = strix::auth::new_token();
    // If already initialized, keep the connection that existing callers use.
    let _ = HUB.set(HubConn {
        port,
        token,
        owner_key: owner_key.clone(),
    });
    let hub = std::thread::Builder::new()
        .name("strix-hub".into())
        .spawn(move || {
            let rt = match tokio::runtime::Runtime::new() {
                Ok(rt) => rt,
                Err(e) => {
                    tracing::error!("Could not create the Hub runtime: {e}");
                    return;
                }
            };
            if let Err(e) = rt.block_on(strix::serve_with_owner(data_dir, port, ct, Some(owner_key))) {
                tracing::warn!(
                    "Could not start the embedded Hub ({e}). Using an existing Hub on port {port} if available"
                );
            }
        })?;
    Ok(hub)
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
    let done = window.with_webview(|webview| {
        // SAFETY: Tauri runs this closure on the main thread, which owns the WebView2 objects.
        // Each COM reference is checked before use and released when it goes out of scope.
        unsafe {
            let Ok(core) = webview.controller().CoreWebView2() else {
                return;
            };
            let Ok(settings) = core.Settings() else {
                return;
            };
            if let Ok(settings5) = settings.cast::<ICoreWebView2Settings5>()
                && let Err(error) = settings5.SetIsPinchZoomEnabled(true)
            {
                tracing::warn!(%error, "Could not enable pinch zoom");
            }
        }
    });
    if let Err(e) = done {
        tracing::warn!("Could not enable pinch gestures in the webview: {e}");
    }
}

/// How long the app waits for the Hub to stop its agents before it exits.
const HUB_STOP_WAIT: Duration = Duration::from_secs(5);

fn shutdown_app<G>(
    stop: &CancellationToken,
    hub: &mut Option<JoinHandle<()>>,
    logging: &mut Option<G>,
) {
    stop.cancel();
    // Clear pending attempts and release the lock before canceling their PTYs.
    for session in LOGIN_SESSIONS.drain() {
        session.cancel();
    }
    // Exiting now would leave the agents of running turns behind.
    if let Some(hub) = hub.take() {
        let deadline = Instant::now() + HUB_STOP_WAIT;
        while !hub.is_finished() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
        if !hub.is_finished() {
            tracing::warn!("The Hub did not stop before the app closed");
        }
    }
    // Tauri exits the process without unwinding the main stack, and startup errors exit directly.
    drop(logging.take());
}

fn handle_startup_build_error<G, E: std::fmt::Display>(
    error: &E,
    stop: &CancellationToken,
    hub: &mut Option<JoinHandle<()>>,
    logging: &mut Option<G>,
) {
    tracing::error!(
        event = "tauri_startup_build_failed",
        %error,
        "Could not open the Strix window"
    );
    shutdown_app(stop, hub, logging);
}

/// How long after [`HUB_STOP_WAIT`] a signalled app may still take to close its window.
#[cfg(unix)]
const WINDOW_CLOSE_WAIT: Duration = Duration::from_secs(1);

/// A signal would kill the app without `RunEvent::Exit` and leave its agents running. Listen
/// from before the Hub starts, and put the app handle in the result once the app is built.
#[cfg(unix)]
fn exit_on_stop_signal(stop: CancellationToken) -> Arc<OnceLock<tauri::AppHandle>> {
    let window = Arc::new(OnceLock::<tauri::AppHandle>::new());
    let built = window.clone();
    tauri::async_runtime::spawn(async move {
        strix::stop_signal().await;
        tracing::info!("Received a stop signal");
        // Stops the agents even when the window thread does not answer.
        stop.cancel();
        if let Some(app) = built.get() {
            app.exit(0);
        }
        // The signal no longer kills the app by itself, so a stuck window must not keep it open.
        tokio::time::sleep(HUB_STOP_WAIT + WINDOW_CLOSE_WAIT).await;
        for session in LOGIN_SESSIONS.drain() {
            session.cancel();
        }
        std::process::exit(0);
    });
    window
}

/// Running the app.
pub fn run() {
    let mut logging = strix::logging::init_logging(&strix::data_dir(), "app.log");
    let ct = CancellationToken::new();
    #[cfg(unix)]
    let window = exit_on_stop_signal(ct.clone());
    let mut hub = match start_hub(ct.clone()) {
        Ok(hub) => Some(hub),
        Err(e) => {
            tracing::error!("Could not start the Hub: {e}");
            None
        }
    };
    let shutdown = Arc::new(ct);
    let app = match tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .register_asynchronous_uri_scheme_protocol("strixcanvas", |_ctx, request, responder| {
            let path = canvas_protocol::urlencoding_decode(request.uri().path());
            std::thread::spawn(move || responder.respond(canvas_protocol::canvas_response(&path)));
        })
        .invoke_handler(tauri::generate_handler![
            api,
            api_file,
            start_login,
            send_login_input,
            cancel_login,
            read_local_file,
            ui_log::log_ui_error
        ])
        .setup(|_app| {
            #[cfg(windows)]
            enable_pinch_events(_app.handle());
            Ok(())
        })
        .build(tauri::generate_context!())
    {
        Ok(app) => app,
        Err(error) => {
            handle_startup_build_error(&error, &shutdown, &mut hub, &mut logging);
            std::process::exit(1);
        }
    };
    #[cfg(unix)]
    window.get_or_init(|| app.handle().clone());
    let stop = shutdown.clone();
    app.run(move |_, event| {
        if let tauri::RunEvent::Exit = event {
            shutdown_app(&stop, &mut hub, &mut logging);
        }
    });
}

#[cfg(test)]
mod tests {
    #[test]
    fn file_responses_hash_the_returned_bytes() {
        const ABC: &str = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        for mime in ["image/png", "text/plain"] {
            assert_eq!(super::data_file(mime.into(), b"abc").sha256, ABC);
        }
    }

    /// Tauri is default to self-pull and drop, so webview on Windows doesn't accept HTML5 events so
    /// Releasing files into the chat doesn't work.
    #[test]
    fn html5_drag_drop_is_enabled() {
        let conf: serde_json::Value =
            serde_json::from_str(include_str!("../tauri.conf.json")).unwrap();
        assert_eq!(conf["app"]["windows"][0]["dragDropEnabled"], false);
    }

    #[test]
    fn startup_build_error_stops_hub_and_flushes_logging() {
        use std::sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        };

        struct DropFlag(Arc<AtomicBool>);
        impl Drop for DropFlag {
            fn drop(&mut self) {
                self.0.store(true, Ordering::SeqCst);
            }
        }

        let ct = tokio_util::sync::CancellationToken::new();
        let flushed = Arc::new(AtomicBool::new(false));
        let mut logging = Some(DropFlag(Arc::clone(&flushed)));

        let stopped = Arc::new(AtomicBool::new(false));
        let mut hub = Some(std::thread::spawn({
            let (ct, stopped) = (ct.clone(), Arc::clone(&stopped));
            move || {
                while !ct.is_cancelled() {
                    std::thread::yield_now();
                }
                std::thread::sleep(std::time::Duration::from_millis(100));
                stopped.store(true, Ordering::SeqCst);
            }
        }));

        super::handle_startup_build_error(&"window init failed", &ct, &mut hub, &mut logging);

        assert!(stopped.load(Ordering::SeqCst), "the Hub was not awaited");

        assert!(ct.is_cancelled());
        assert!(flushed.load(Ordering::SeqCst));
        assert!(logging.is_none());
    }
}
