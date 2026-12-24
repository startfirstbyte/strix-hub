//! Resolve the `claude` executable, configure MCP, and explain sign-in errors.

use std::path::{Path, PathBuf};

use anyhow::Result;
use serde_json::json;

/// The user command specifies through the environment variable, if any.
fn claude_override(var: impl Fn(&str) -> Option<std::ffi::OsString>) -> Option<PathBuf> {
    var("STRIX_CLAUDE_CMD")
        .or_else(|| var("STRIX_SECRETARY_CMD"))
        .map(PathBuf::from)
}

/// Find the `claude` command: the `STRIX_CLAUDE_CMD` variable (the former `STRIX_SECRETARY_CMD` name is still received),
/// Then the path, then the path. `~/.local/bin`.
pub(crate) fn find_claude() -> Option<PathBuf> {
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

/// Configure the original MCP for agent Claude (with a token, located in the user's data folder).
pub fn write_mcp_config(path: &Path, port: u16, token: &str) -> Result<()> {
    let cfg = json!({"mcpServers": {"strix": {
        "type": "http",
        "url": format!("http://127.0.0.1:{port}/mcp"),
        "headers": {"Authorization": format!("Bearer {token}")}
    }}});
    std::fs::write(path, serde_json::to_vec_pretty(&cfg)?)?;
    Ok(())
}

/// Lowercase text that shows a CLI turn failed because of its sign-in.
const SIGN_IN_FAILURES: [&str; 4] = ["authenticate", "oauth", "/login", "not logged in"];

/// The Claude Code login error is corrected, as the user only sees this line.
pub(crate) fn explain(msg: &str) -> String {
    let lower = msg.to_lowercase();
    if SIGN_IN_FAILURES
        .iter()
        .any(|failure| lower.contains(failure))
    {
        format!(
            "{msg}. The CLI sign-in may have expired. Open Connections, select Sign in, and resend your message."
        )
    } else {
        msg.to_string()
    }
}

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

    #[test]
    fn explains_each_sign_in_wording_in_any_case() {
        for message in [
            "AUTHENTICATE first",
            "OAuth expired",
            "Run /Login",
            "Not logged in",
        ] {
            let explained = super::explain(message);
            assert!(explained.starts_with(message), "{explained}");
            assert!(explained.contains("Sign in"), "{explained}");
        }
    }
}
