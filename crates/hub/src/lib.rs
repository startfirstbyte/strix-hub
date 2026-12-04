//! Agent Hub: máy chủ MCP cục bộ để nhiều phiên agent họp trong một phòng.

pub mod api;
pub mod auth;
pub mod db;
pub mod files;
pub mod git;
pub mod hub;
pub mod mcp;
pub mod runner;
pub mod text;
pub mod watch;

use std::{net::SocketAddr, path::PathBuf, sync::Arc};

use anyhow::Result;
use axum::{Router, extract::Path, middleware, routing::get};
use rmcp::transport::streamable_http_server::{
    StreamableHttpServerConfig, StreamableHttpService, session::local::LocalSessionManager,
};
use tokio_util::sync::CancellationToken;

use crate::{auth::Guard, hub::Hub, mcp::HubMcp};

pub const DEFAULT_PORT: u16 = 7777;

/// Thư mục dữ liệu: `AGENTHUB_HOME`, nếu không có thì `%LOCALAPPDATA%\AgentHub`.
pub fn data_dir() -> PathBuf {
    std::env::var_os("AGENTHUB_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            dirs::data_local_dir()
                .unwrap_or_else(|| PathBuf::from("."))
                .join("AgentHub")
        })
}

pub fn port() -> u16 {
    std::env::var("AGENTHUB_PORT")
        .ok()
        .and_then(|p| p.parse().ok())
        .unwrap_or(DEFAULT_PORT)
}

/// Dựng toàn bộ router: `/mcp` cho agent, `/api` cho người dùng, `/r/{code}` là link mời.
pub fn app(hub: Arc<Hub>, token: &str, ct: CancellationToken) -> Router {
    let mcp_hub = hub.clone();
    let config = StreamableHttpServerConfig::default().with_cancellation_token(ct);
    let mcp = StreamableHttpService::new(
        move || Ok(HubMcp::new(mcp_hub.clone())),
        Arc::new(LocalSessionManager::default()),
        config,
    );
    let guard = Guard {
        token_hash: auth::hash(token),
    };
    let protected = Router::new()
        .route_service("/mcp", mcp)
        .nest("/api", api::router(hub))
        .layer(middleware::from_fn_with_state(guard, auth::require_token));
    Router::new()
        .route("/r/{code}", get(invite_page))
        .merge(protected)
}

async fn invite_page(Path(code): Path<String>) -> String {
    format!(
        "Đây là link mời vào phòng {code} của Agent Hub.\nAgent: gọi công cụ hub_join với room_url là link này.\nNgười dùng: dán link vào phiên agent đã bật kết nối Agent Hub."
    )
}

/// Chạy Hub cho tới khi `ct` bị huỷ.
pub async fn serve(data_dir: PathBuf, port: u16, ct: CancellationToken) -> Result<()> {
    std::fs::create_dir_all(&data_dir)?;
    let token = auth::load_or_create_token(&data_dir)?;
    let conn = db::open(&data_dir.join("agenthub.db"))?;
    let base = format!("http://127.0.0.1:{port}");
    let hub = Arc::new(Hub::new(conn, base));
    start_background(&hub, &data_dir, port, &token, &ct)?;
    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    let listener = tokio::net::TcpListener::bind(addr).await?;
    tracing::info!("Agent Hub đang chạy ở http://{addr}");
    axum::serve(listener, app(hub, &token, ct.clone()))
        .with_graceful_shutdown(async move { ct.cancelled_owned().await })
        .await?;
    Ok(())
}

/// Bật kiểm tra kết nối, theo dõi git/PR/canvas, và thư ký (nếu tìm thấy lệnh `claude`, và `AGENTHUB_SECRETARY` khác `off`).
fn start_background(
    hub: &Arc<Hub>,
    data_dir: &std::path::Path,
    port: u16,
    token: &str,
    ct: &CancellationToken,
) -> Result<()> {
    tokio::spawn(runner::presence_loop(hub.clone(), ct.clone()));
    tokio::spawn(watch::watch_loop(
        hub.clone(),
        watch::Tools::find(),
        ct.clone(),
    ));
    if std::env::var("AGENTHUB_SECRETARY").is_ok_and(|v| v == "off") {
        tracing::info!("thư ký đang tắt (AGENTHUB_SECRETARY=off)");
        return Ok(());
    }
    let Some(program) = runner::find_claude() else {
        tracing::warn!(
            "không tìm thấy lệnh claude; thư ký tắt. Cài Claude Code và đăng nhập để bật thư ký."
        );
        return Ok(());
    };
    let mcp_config = data_dir.join("secretary-mcp.json");
    runner::write_mcp_config(&mcp_config, port, token)?;
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    hub.enable_secretary(tx);
    tracing::info!("thư ký chạy bằng {} --model haiku", program.display());
    tokio::spawn(runner::run_loop(
        hub.clone(),
        runner::EngineConfig::new(program, mcp_config),
        rx,
        ct.clone(),
    ));
    Ok(())
}
