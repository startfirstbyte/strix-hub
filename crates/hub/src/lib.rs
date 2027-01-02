//! Strix: Local MCP server for multiple agent sessions meeting in one room.
#![cfg_attr(
    test,
    allow(
        clippy::too_many_lines,
        clippy::cognitive_complexity,
        clippy::match_wildcard_for_single_variants,
        clippy::disallowed_methods,
        reason = "a test may run one long scenario, match one case and lock directly"
    )
)]

pub mod agents;
mod dependencies;
mod harness;
pub mod hub;
pub mod logging;
pub(crate) mod mcp_servers;
pub(crate) mod permissions;
mod projects;
mod rooms;
mod skills;
mod storage;
mod sync;
pub(crate) mod tasks;
pub mod text;
mod transport;

pub(crate) use sync::lock_or_recover;

// Public routes for CLI, Tauri and integrated testing.
pub(crate) use agents::{activity, cli_shim};
pub use agents::{login, memguard, proctree, runner};
pub use projects::{git, watch};
pub(crate) use rooms::design_rules;
pub use rooms::files;
pub use storage::db;
pub(crate) use transport::mcp;
pub use transport::{api, app, app_with_agent_token, auth};

use std::{net::SocketAddr, path::PathBuf, sync::Arc};

use anyhow::{Context, Result};
use tokio_util::sync::CancellationToken;

use crate::hub::Hub;

pub(crate) const DEFAULT_PORT: u16 = 7777;

/// Data directory: `STRIX_HOME`, if not then `%LOCALAPPDATA%\Strix`.
///
/// The old version called Agent Hub is stored in `%LOCALAPPDATA%\AgentHub`: if only the old folder
/// Then change its name to `agenthub.db`, to keep room and tokens.
#[expect(
    clippy::print_stderr,
    reason = "the data directory holds the logs, so this runs before logging starts"
)]
pub fn data_dir() -> PathBuf {
    if let Some(p) = std::env::var_os("STRIX_HOME") {
        return PathBuf::from(p);
    }
    let base = dirs::data_local_dir().unwrap_or_else(|| PathBuf::from("."));
    let dir = base.join("Strix");
    let old = base.join("AgentHub");
    if !dir.exists() && old.is_dir() {
        // The legacy directory needs to move before file logging can initialize.
        match std::fs::rename(&old, &dir) {
            Ok(()) => {
                for ext in ["", "-wal", "-shm"] {
                    let source = dir.join(format!("agenthub.db{ext}"));
                    let target = dir.join(format!("strix.db{ext}"));
                    if let Err(error) = std::fs::rename(&source, &target)
                        && error.kind() != std::io::ErrorKind::NotFound
                    {
                        eprintln!("Could not migrate {}: {error}", source.display());
                    }
                }
            }
            Err(error) => eprintln!("Could not migrate the legacy Strix data directory: {error}"),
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

/// Wait for Ctrl-C, or on Unix also a termination request or a closed terminal. Agents run in
/// process groups of their own, so these signals do not reach them and the Hub has to stop them.
pub async fn stop_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        if let (Ok(mut term), Ok(mut hangup)) = (
            signal(SignalKind::terminate()),
            signal(SignalKind::hangup()),
        ) {
            tokio::select! {
                _ = tokio::signal::ctrl_c() => {}
                _ = term.recv() => {}
                _ = hangup.recv() => {}
            }
            return;
        }
    }
    // Stop the Hub if the signal handler fails, as when Ctrl-C arrives.
    // rules-check: allow rust-7-discarded-result an error also has to stop the Hub
    let _ = tokio::signal::ctrl_c().await;
}

/// Run the Hub until `ct` is cancelled. Running agent turns are stopped before it returns.
pub async fn serve(data_dir: PathBuf, port: u16, ct: CancellationToken) -> Result<()> {
    serve_with_owner(data_dir, port, ct, None).await
}

/// Like `serve`, with the desktop app's in-memory key. Only a request carrying it can
/// enable Full access; without a key the Hub refuses to enable it.
pub async fn serve_with_owner(
    data_dir: PathBuf,
    port: u16,
    ct: CancellationToken,
    owner_key: Option<String>,
) -> Result<()> {
    std::fs::create_dir_all(&data_dir)?;
    let _data_dir_lock = lock_data_dir(&data_dir)?;
    let token = auth::load_or_create_token(&data_dir)?;
    let conn = db::open(&data_dir.join("strix.db"))?;
    let hub = Arc::new(Hub::for_data_dir(conn, &data_dir));
    if let Some(key) = owner_key {
        hub.set_owner_key(&key);
        #[cfg(not(test))]
        hub.init_mcp_secrets();
    }
    // Agents never receive the user's token, so they cannot call `/api` with what Strix gives them.
    let agent_token = auth::new_token();
    // Hold the gate ahead. If there's another Hub, stop here, don't touch the agent it's running on.
    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    let listener = tokio::net::TcpListener::bind(addr).await?;
    // Also ends the background work when the server itself fails.
    let background = ct.child_token();
    let agents = start_background(&hub, &data_dir, port, &agent_token, &background)?;
    tracing::info!("Strix is listening on http://{addr}");
    let router = app_with_agent_token(hub.clone(), &token, &agent_token, ct.clone());
    let signal = ct.clone();
    let http = async move {
        axum::serve(listener, router)
            .with_graceful_shutdown(signal.cancelled_owned())
            .await
    };
    let served = drain_with_clients(&hub, ct, http).await;
    background.cancel();
    if let Err(error) = agents.await {
        tracing::warn!(%error, "The agent loop did not end cleanly");
    }
    Ok(served?)
}

// HTTP requests can themselves be waiting on MCP. Stop both concurrently.
async fn drain_with_clients<T>(
    hub: &Hub,
    ct: CancellationToken,
    http: impl Future<Output = T>,
) -> T {
    tokio::pin!(http);
    tokio::select! {
        result = &mut http => {
            hub.mcp_clients.stop_all().await;
            result
        }
        _ = ct.cancelled() => {
            let (result, ()) = tokio::join!(http, hub.mcp_clients.stop_all());
            result
        }
    }
}

fn lock_data_dir(data_dir: &std::path::Path) -> Result<std::fs::File> {
    // Maintain the file intact so that every process is always the same file, even after the Hub is turned off.
    let file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(data_dir.join("hub.lock"))?;
    file.try_lock()
        .with_context(|| format!("Could not lock data directory {}", data_dir.display()))?;
    Ok(file)
}

/// Clean up old data, track git/PR/canvas, and run the agent loop that Strix opens.
/// The returned task ends after `ct` is cancelled and the running turns have stopped.
fn start_background(
    hub: &Arc<Hub>,
    data_dir: &std::path::Path,
    port: u16,
    token: &str,
    ct: &CancellationToken,
) -> Result<tokio::task::JoinHandle<()>> {
    // Pre-set the runs: without RAM, they won't open the new runs.
    hub.guard_memory(memguard::MemoryGuard::from_env());
    tokio::spawn(storage::maintenance::cleanup_loop(hub.clone(), ct.clone()));
    tokio::spawn(watch::watch_loop(
        hub.clone(),
        watch::Tools::find(),
        ct.clone(),
    ));
    // Cut off the first run: get the agent to wait before the agent round runs.
    if let Err(e) = hub.reset_interrupted_turns() {
        tracing::warn!("Could not reset interrupted turns: {e}");
    }
    tokio::spawn(tasks::gate_timeout_loop(hub.clone(), ct.clone()));
    // Strix self-opening agent: run when there is claude or agy on the machine.
    remove_old_mcp_configs(data_dir);
    let claude_mcp = data_dir.join("claude-mcp.json");
    runner::write_mcp_config(&claude_mcp, port, token)?;
    // An isolated instance (STRIX_ISOLATED set, e.g. a dev Hub on another port) must not rewrite
    // the shared Antigravity MCP config, or it would disconnect the main Hub.
    let isolated = std::env::var("STRIX_ISOLATED").is_ok_and(|v| !matches!(v.trim(), "" | "0"));
    if !isolated
        && agents::find_agy().is_some()
        && let Some(home) = dirs::home_dir()
        && let Err(e) = agents::ensure_agy_config(&home, port, token)
    {
        tracing::warn!("Could not configure Antigravity CLI for Strix: {e}");
    }
    // The "once" rule of the agy is left over from the previous run (the Hub shut down mid-turn).
    agents::cleanup_once_agy_rules(hub);
    Ok(tokio::spawn(agents::agent_loop(
        hub.clone(),
        agents::AgentEngine {
            claude: runner::find_claude(),
            antigravity: agents::find_cli(agents::Provider::Antigravity),
            codex: agents::find_cli(agents::Provider::Codex),
            claude_mcp,
            timeout: agents::turn_timeout(),
        },
        ct.clone(),
    )))
}

/// The MCP configuration wheel still contains tokens that no one uses anymore: the old fixed name or according to member_id,
/// and the nonce of Claude's turn is cut.
fn remove_old_mcp_configs(data_dir: &std::path::Path) {
    let warn = |path: &std::path::Path, e: std::io::Error| {
        if e.kind() != std::io::ErrorKind::NotFound {
            tracing::warn!(
                "Could not delete {} (contains a token): {e}",
                path.display()
            );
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
/// Parallel tests can cache `debug!` callsites as disabled before a scoped subscriber exists.
/// A process-wide debug subscriber keeps them enabled so scoped captures see every event.
pub(crate) fn keep_debug_callsites_enabled() {
    static INSTALLED: std::sync::Once = std::sync::Once::new();
    INSTALLED.call_once(|| {
        let _ = tracing::subscriber::set_global_default(
            tracing_subscriber::fmt()
                .with_max_level(tracing::Level::DEBUG)
                .with_writer(std::io::sink)
                .finish(),
        );
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The port has another hub: stop now, the agent is running the hub's turn.
    #[tokio::test]
    async fn busy_port_leaves_running_agents_alone() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("strix.db");
        let first = Hub::new(db::open(&path).unwrap());
        let room = first
            .create_room("", "Work", Some(dir.path().to_str().unwrap()), "review")
            .unwrap();
        first
            .launch_test_agent(&room.code, agents::Provider::Claude, &["Code"])
            .unwrap();
        first
            .conn()
            .execute("UPDATE members SET status = 'working'", [])
            .unwrap();
        let busy = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = busy.local_addr().unwrap().port();
        let second = serve(dir.path().to_path_buf(), port, CancellationToken::new()).await;
        assert!(second.is_err());
        assert_eq!(
            first.members(&room.code).unwrap()[0].status,
            crate::hub::MemberStatus::Working
        );
    }

    #[tokio::test]
    async fn busy_data_dir_preserves_active_turn_config() {
        let dir = tempfile::tempdir().unwrap();
        let owner = lock_data_dir(dir.path()).unwrap();
        let config = agents::turn_mcp_path(&dir.path().join("claude-mcp.json"), 7);
        std::fs::write(&config, "active").unwrap();
        let ct = CancellationToken::new();
        ct.cancel();
        let err = serve(dir.path().to_owned(), 0, ct).await.unwrap_err();
        assert!(matches!(
            err.downcast_ref::<std::fs::TryLockError>(),
            Some(std::fs::TryLockError::WouldBlock)
        ));
        assert_eq!(std::fs::read_to_string(config).unwrap(), "active");
        drop(owner);
        lock_data_dir(dir.path()).unwrap();
    }

    #[test]
    fn old_mcp_configs_with_tokens_are_removed() {
        let dir = tempfile::tempdir().unwrap();
        let generated = ["secretary-mcp.json", "agent-mcp.json", "agent-mcp-7.json"];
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
