//! Phần dùng chung quanh lệnh `claude` (tìm lệnh, cấu hình MCP, giải thích lỗi) và vòng
//! kiểm tra kết nối.

use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use anyhow::Result;
use serde_json::json;
use tokio_util::sync::CancellationToken;

use crate::hub::Hub;

/// Lệnh người dùng chỉ định qua biến môi trường, nếu có.
fn claude_override(var: impl Fn(&str) -> Option<std::ffi::OsString>) -> Option<PathBuf> {
    var("STRIX_CLAUDE_CMD")
        .or_else(|| var("STRIX_SECRETARY_CMD"))
        .map(PathBuf::from)
}

/// Tìm lệnh `claude`: biến `STRIX_CLAUDE_CMD` (tên cũ `STRIX_SECRETARY_CMD` vẫn nhận),
/// rồi PATH, rồi `~/.local/bin`.
pub fn find_claude() -> Option<PathBuf> {
    if let Some(p) = claude_override(|name| std::env::var_os(name)) {
        return Some(p);
    }
    let names: &[&str] = if cfg!(windows) {
        &["claude.exe", "claude.cmd"]
    } else {
        &["claude"]
    };
    let mut dirs: Vec<PathBuf> = std::env::var_os("PATH")
        .map(|p| std::env::split_paths(&p).collect())
        .unwrap_or_default();
    if let Some(home) = dirs::home_dir() {
        dirs.push(home.join(".local").join("bin"));
    }
    dirs.iter()
        .flat_map(|d| names.iter().map(move |n| d.join(n)))
        .find(|p| p.is_file())
}

/// Ghi cấu hình MCP gốc cho agent Claude (có token, nằm trong thư mục dữ liệu của người dùng).
pub fn write_mcp_config(path: &Path, port: u16, token: &str) -> Result<()> {
    let cfg = json!({"mcpServers": {"strix": {
        "type": "http",
        "url": format!("http://127.0.0.1:{port}/mcp"),
        "headers": {"Authorization": format!("Bearer {token}")}
    }}});
    std::fs::write(path, serde_json::to_vec_pretty(&cfg)?)?;
    Ok(())
}

/// Lỗi đăng nhập của Claude Code kèm cách sửa, vì người dùng chỉ thấy dòng này.
pub(crate) fn explain(msg: &str) -> String {
    let lower = msg.to_lowercase();
    if lower.contains("authenticate")
        || lower.contains("oauth")
        || lower.contains("/login")
        || lower.contains("not logged in")
    {
        format!(
            "{msg}. Claude Code đã hết phiên đăng nhập: mở màn Connections, bấm Sign in (gõ /login nếu được hỏi), rồi nhắn lại."
        )
    } else {
        msg.to_string()
    }
}

/// Mỗi 30 giây đánh dấu các phiên mất kết nối.
pub async fn presence_loop(hub: Arc<Hub>, ct: CancellationToken) {
    let mut tick = tokio::time::interval(Duration::from_secs(30));
    // Dọn dữ liệu cũ lúc khởi động rồi mỗi 6 giờ.
    let mut next_cleanup = tokio::time::Instant::now();
    loop {
        tokio::select! {
            _ = ct.cancelled() => break,
            _ = tick.tick() => {
                if let Err(e) = hub.sweep_presence() {
                    tracing::warn!("kiểm tra kết nối: {e}");
                }
                if tokio::time::Instant::now() >= next_cleanup {
                    next_cleanup = tokio::time::Instant::now() + CLEANUP_EVERY;
                    match hub.sweep_old_data() {
                        Ok((0, 0)) => {}
                        Ok((requests, inbox)) => tracing::info!(
                            "dọn dữ liệu cũ: {requests} yêu cầu quyền, {inbox} dòng inbox đã giao"
                        ),
                        Err(e) => tracing::warn!("dọn dữ liệu cũ: {e}"),
                    }
                }
            }
        }
    }
}

const CLEANUP_EVERY: Duration = Duration::from_secs(6 * 3600);

#[cfg(test)]
mod tests {
    #[test]
    fn claude_command_override_keeps_the_old_name_as_fallback() {
        let find = |vars: &[(&str, &str)]| {
            super::claude_override(|name| {
                vars.iter()
                    .find(|(k, _)| *k == name)
                    .map(|(_, v)| (*v).into())
            })
        };
        assert_eq!(find(&[]), None);
        assert_eq!(find(&[("STRIX_SECRETARY_CMD", "cu")]), Some("cu".into()));
        assert_eq!(
            find(&[("STRIX_SECRETARY_CMD", "cu"), ("STRIX_CLAUDE_CMD", "moi")]),
            Some("moi".into())
        );
    }

    #[test]
    fn explains_login_errors() {
        let explained = super::explain("Failed to authenticate: OAuth session expired");
        assert!(explained.contains("Connections"));
        assert!(explained.contains("Sign in"));
        assert_eq!(super::explain("timeout"), "timeout");
    }
}
