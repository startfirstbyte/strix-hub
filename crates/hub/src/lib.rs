//! Strix: máy chủ MCP cục bộ để nhiều phiên agent họp trong một phòng.

pub mod activity;
pub mod agents;
mod antigravity;
mod claude;
mod codex;
pub mod api;
pub mod auth;
pub mod cli_shim;
pub mod db;
pub mod files;
pub mod git;
pub mod hub;
pub mod login;
pub mod mcp;
pub mod memguard;
pub mod permissions;
pub mod proctree;
pub mod role_library;
pub mod runner;
pub mod tasks;
pub mod text;
pub mod watch;

use std::{net::SocketAddr, path::PathBuf, sync::Arc};

use anyhow::Result;
use axum::{Router, middleware};
use rmcp::transport::streamable_http_server::{
    StreamableHttpServerConfig, StreamableHttpService, session::local::LocalSessionManager,
};
use tokio_util::sync::CancellationToken;

use crate::{auth::Guard, hub::Hub, mcp::HubMcp};

pub const DEFAULT_PORT: u16 = 7777;

/// Thư mục dữ liệu: `STRIX_HOME`, nếu không có thì `%LOCALAPPDATA%\Strix`.
///
/// Bản cũ tên Agent Hub lưu ở `%LOCALAPPDATA%\AgentHub`: nếu chỉ có thư mục cũ
/// thì đổi tên nó (kèm `agenthub.db`) sang tên mới, để giữ phòng và token.
pub fn data_dir() -> PathBuf {
    if let Some(p) = std::env::var_os("STRIX_HOME") {
        return PathBuf::from(p);
    }
    let base = dirs::data_local_dir().unwrap_or_else(|| PathBuf::from("."));
    let dir = base.join("Strix");
    let old = base.join("AgentHub");
    if !dir.exists() && old.is_dir() && std::fs::rename(&old, &dir).is_ok() {
        let _ = std::fs::rename(dir.join("agenthub.db"), dir.join("strix.db"));
        for ext in ["-wal", "-shm"] {
            let _ = std::fs::rename(
                dir.join(format!("agenthub.db{ext}")),
                dir.join(format!("strix.db{ext}")),
            );
        }
    }
    dir
}

pub fn port() -> u16 {
    std::env::var("STRIX_PORT")
        .ok()
        .and_then(|p| p.parse().ok())
        .unwrap_or(DEFAULT_PORT)
}

/// Dựng toàn bộ router: `/mcp` cho agent do Strix mở, `/api` cho người dùng.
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
    Router::new().merge(protected)
}

/// Chạy Hub cho tới khi `ct` bị huỷ.
pub async fn serve(data_dir: PathBuf, port: u16, ct: CancellationToken) -> Result<()> {
    std::fs::create_dir_all(&data_dir)?;
    let token = auth::load_or_create_token(&data_dir)?;
    let conn = db::open(&data_dir.join("strix.db"))?;
    let base = format!("http://127.0.0.1:{port}");
    let hub = Arc::new(Hub::new(conn, base));
    // Giữ cổng trước: nếu đã có Hub khác thì dừng ở đây, không đụng agent nó đang chạy.
    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    let listener = tokio::net::TcpListener::bind(addr).await?;
    start_background(&hub, &data_dir, port, &token, &ct)?;
    tracing::info!("Strix đang chạy ở http://{addr}");
    axum::serve(listener, app(hub, &token, ct.clone()))
        .with_graceful_shutdown(async move { ct.cancelled_owned().await })
        .await?;
    Ok(())
}

/// Bật dọn dữ liệu cũ, theo dõi git/PR/canvas, và vòng chạy agent do Strix mở.
fn start_background(
    hub: &Arc<Hub>,
    data_dir: &std::path::Path,
    port: u16,
    token: &str,
    ct: &CancellationToken,
) -> Result<()> {
    // Đặt trước các vòng chạy: thiếu RAM thì chúng không mở lượt mới.
    hub.guard_memory(memguard::MemoryGuard::from_env());
    tokio::spawn(runner::cleanup_loop(hub.clone(), ct.clone()));
    tokio::spawn(watch::watch_loop(
        hub.clone(),
        watch::Tools::find(),
        ct.clone(),
    ));
    // Lượt bị cắt ngang lần chạy trước: đưa agent về chờ trước khi vòng agent chạy.
    if let Err(e) = hub.reset_interrupted_turns() {
        tracing::warn!("không đặt lại được lượt dở dang: {e}");
    }
    // Agent do Strix tự mở: chạy được khi có claude hoặc agy trên máy.
    remove_old_mcp_configs(data_dir);
    let claude_mcp = data_dir.join("claude-mcp.json");
    runner::write_mcp_config(&claude_mcp, port, token)?;
    if agents::find_agy().is_some()
        && let Some(home) = dirs::home_dir()
        && let Err(e) = agents::ensure_agy_config(&home, port, token)
    {
        tracing::warn!("chưa chuẩn bị được Antigravity CLI cho Strix: {e}");
    }
    // Quy tắc quyền "một lần" của agy còn sót từ lần chạy trước (Hub tắt giữa lượt).
    agents::cleanup_once_agy_rules(hub);
    tokio::spawn(agents::agent_loop(
        hub.clone(),
        agents::AgentEngine {
            claude: runner::find_claude(),
            antigravity: agents::find_cli(agents::Provider::Antigravity),
            codex: agents::find_cli(agents::Provider::Codex),
            claude_mcp,
            timeout: agents::TURN_TIMEOUT,
        },
        ct.clone(),
    ));
    Ok(())
}

/// Xoá cấu hình MCP còn chứa token mà không ai dùng nữa: tên cũ cố định hoặc theo member_id,
/// và tên có nonce của lượt Claude bị cắt ngang (Hub tắt giữa lượt).
fn remove_old_mcp_configs(data_dir: &std::path::Path) {
    let warn = |path: &std::path::Path, e: std::io::Error| {
        if e.kind() != std::io::ErrorKind::NotFound {
            tracing::warn!("không xoá được {} (file có token): {e}", path.display());
        }
    };
    for name in ["secretary-mcp.json", "agent-mcp.json"] {
        let path = data_dir.join(name);
        if let Err(e) = std::fs::remove_file(&path) {
            warn(&path, e);
        }
    }
    let entries = match std::fs::read_dir(data_dir) {
        Ok(entries) => entries,
        Err(e) => {
            warn(data_dir, e);
            return;
        }
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        if name.to_str().is_some_and(agents::is_member_mcp_filename)
            && entry.file_type().is_ok_and(|t| t.is_file())
        {
            let path = entry.path();
            if let Err(e) = std::fs::remove_file(&path) {
                warn(&path, e);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Cổng đã có Hub khác: dừng ngay, agent đang chạy lượt của Hub kia giữ nguyên.
    #[tokio::test]
    async fn busy_port_leaves_running_agents_alone() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("strix.db");
        let first = Hub::new(db::open(&path).unwrap(), "http://127.0.0.1:7777");
        let room = first
            .create_room("", "việc", Some(dir.path().to_str().unwrap()), "review")
            .unwrap();
        first
            .launch_agent(&room.code, agents::Provider::Claude, "Coder", None, None)
            .unwrap();
        first
            .conn()
            .execute("UPDATE members SET status = 'working'", [])
            .unwrap();
        let busy = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = busy.local_addr().unwrap().port();
        let second = serve(dir.path().to_path_buf(), port, CancellationToken::new()).await;
        assert!(second.is_err());
        assert_eq!(first.members(&room.code).unwrap()[0].status, "working");
    }

    #[test]
    fn old_mcp_configs_with_tokens_are_removed() {
        let dir = tempfile::tempdir().unwrap();
        let generated = [
            "secretary-mcp.json",
            "agent-mcp.json",
            "agent-mcp-7.json",
        ];
        let keep = [
            "claude-mcp.json",
            "agent-notes.json",
            "agent-mcp-7.txt",
            "agent-mcp-backup.json",
            "agent-mcp-7-backup.json",
            "agent-mcp-backup-0123456789ab.json",
            "agent-mcp-7-0123456789a.json",
            "agent-mcp-7-0123456789ag.json",
            "agent-mcp-7-0123456789ab-extra.json",
        ];
        for name in generated.into_iter().chain(keep) {
            std::fs::write(dir.path().join(name), "token").unwrap();
        }
        let current = agents::turn_mcp_path(&dir.path().join("claude-mcp.json"), 123);
        std::fs::write(&current, "token").unwrap();
        let subdir = dir.path().join("agent-mcp-8.json");
        std::fs::create_dir(&subdir).unwrap();
        remove_old_mcp_configs(dir.path());
        remove_old_mcp_configs(dir.path());
        for name in generated {
            assert!(!dir.path().join(name).exists(), "{name}");
        }
        assert!(!current.exists());
        for name in keep {
            assert_eq!(
                std::fs::read_to_string(dir.path().join(name)).unwrap(),
                "token",
                "{name}"
            );
        }
        assert!(subdir.is_dir());
    }
}
