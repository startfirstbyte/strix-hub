//! Khai báo máy chủ `strix` cho Claude Code của người dùng bằng chính CLI của nó
//! (`claude mcp add --scope user`), không sửa thẳng `~/.claude.json`.
//!
//! Chỉ chạy khi người dùng bấm nút ở màn Connections của app; không có route `/api`
//! để agent cầm token không tự gọi được.

use std::{
    path::Path,
    process::{Output, Stdio},
    time::Duration,
};

use anyhow::{Context, Result, bail};

use crate::{agents, proctree};

/// Mỗi lệnh `claude mcp ...` chạy quá chừng này thì dừng.
const TIMEOUT: Duration = Duration::from_secs(30);
/// Câu CLI in ra khi mục `strix` đã có sẵn (thoát mã 1).
const EXISTS: &str = "MCP server strix already exists in user config";

/// Thêm máy chủ `strix` vào cấu hình user của Claude Code. Đã có sẵn thì gỡ rồi thêm
/// lại để cập nhật token và cổng. Thông báo lỗi trả về không chứa token.
pub async fn register(program: &Path, token: &str, port: u16) -> Result<()> {
    let url = format!("http://127.0.0.1:{port}/mcp");
    let header = format!("Authorization: Bearer {token}");
    // `--header` nhận nhiều giá trị nên phải đứng cuối.
    let add = [
        "mcp",
        "add",
        "--scope",
        "user",
        "--transport",
        "http",
        "strix",
        &url,
        "--header",
        &header,
    ];
    let out = run(program, &add).await?;
    if out.status.success() {
        return Ok(());
    }
    if !said(&out).contains(EXISTS) {
        bail!("claude mcp add lỗi: {}", describe(&out, token));
    }
    let out = run(program, &["mcp", "remove", "--scope", "user", "strix"]).await?;
    if !out.status.success() {
        bail!("claude mcp remove lỗi: {}", describe(&out, token));
    }
    let again = "đã gỡ mục strix cũ nhưng chưa thêm lại được";
    let out = run(program, &add).await.context(again)?;
    if !out.status.success() {
        bail!("{again}: {}", describe(&out, token));
    }
    Ok(())
}

async fn run(program: &Path, args: &[&str]) -> Result<Output> {
    let mut cmd = agents::command(program);
    cmd.args(args).stdin(Stdio::null());
    // Qua `proctree` để khi quá giờ tắt được cả tiến trình con của `claude.cmd`.
    let (child, tree) = proctree::spawn(&mut cmd)
        .with_context(|| format!("không mở được {}", program.display()))?;
    let done = proctree::wait(child, tree, Vec::new(), TIMEOUT).await?;
    done.output.with_context(|| {
        format!(
            "claude không trả lời sau {} giây nên đã dừng",
            TIMEOUT.as_secs()
        )
    })
}

/// Những gì CLI in ra: stderr rồi stdout.
fn said(out: &Output) -> String {
    let both = format!(
        "{}\n{}",
        String::from_utf8_lossy(&out.stderr),
        String::from_utf8_lossy(&out.stdout)
    );
    both.trim().to_string()
}

/// Mô tả lỗi để hiện cho người dùng: che token trước, rồi mới cắt ngắn.
fn describe(out: &Output, token: &str) -> String {
    let mut text = said(out);
    if !token.is_empty() {
        text = text.replace(token, "***");
    }
    if text.is_empty() {
        return out.status.to_string();
    }
    let skip = text.chars().count().saturating_sub(500);
    text.chars().skip(skip).collect()
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    const TOKEN: &str = "tok0123456789abcdef";

    /// `claude` giả: ghi đối số của mỗi lần gọi vào `calls.log` rồi chạy phần thân.
    fn fake(dir: &Path, windows: &[&str], unix: &[&str]) -> PathBuf {
        let (name, head, body, eol) = if cfg!(windows) {
            let head = ["@echo off", ">>\"%~dp0calls.log\" echo %*"];
            ("claude.cmd", head, windows, "\r\n")
        } else {
            let head = [
                "#!/bin/sh",
                "echo \"$*\" >> \"$(dirname \"$0\")/calls.log\"",
            ];
            ("claude", head, unix, "\n")
        };
        let path = dir.join(name);
        let lines: Vec<&str> = head.iter().chain(body).copied().collect();
        std::fs::write(&path, lines.join(eol) + eol).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        path
    }

    /// Các lần gọi đã ghi, bỏ dấu nháy mà Windows thêm quanh đối số.
    fn calls(dir: &Path) -> Vec<String> {
        std::fs::read_to_string(dir.join("calls.log"))
            .unwrap_or_default()
            .lines()
            .map(|l| l.replace('"', "").trim().to_string())
            .collect()
    }

    /// Đối số `add` phải giống lệnh in cho người dùng.
    fn expected_add() -> String {
        crate::connect_snippets(TOKEN, 7777)
            .claude_command
            .replace('"', "")
            .strip_prefix("claude ")
            .unwrap()
            .to_string()
    }

    #[tokio::test]
    async fn adds_the_server_once() {
        let dir = tempfile::tempdir().unwrap();
        let claude = fake(dir.path(), &["exit /b 0"], &["exit 0"]);
        register(&claude, TOKEN, 7777).await.unwrap();
        assert_eq!(calls(dir.path()), [expected_add()]);
    }

    #[tokio::test]
    async fn replaces_an_existing_entry() {
        let dir = tempfile::tempdir().unwrap();
        let claude = fake(
            dir.path(),
            &[
                "if \"%~2\"==\"remove\" (",
                "  >\"%~dp0removed\" echo x",
                "  exit /b 0",
                ")",
                "if exist \"%~dp0removed\" exit /b 0",
                "echo MCP server strix already exists in user config 1>&2",
                "exit /b 1",
            ],
            &[
                "d=\"$(dirname \"$0\")\"",
                "if [ \"$2\" = remove ]; then touch \"$d/removed\"; exit 0; fi",
                "[ -f \"$d/removed\" ] && exit 0",
                "echo 'MCP server strix already exists in user config' >&2",
                "exit 1",
            ],
        );
        register(&claude, TOKEN, 7777).await.unwrap();
        assert_eq!(
            calls(dir.path()),
            [
                expected_add(),
                "mcp remove --scope user strix".to_string(),
                expected_add()
            ]
        );
    }

    #[tokio::test]
    async fn other_errors_keep_the_entry_and_hide_the_token() {
        let dir = tempfile::tempdir().unwrap();
        // Lỗi nhắc lại toàn bộ đối số, gồm cả header có token, ở cả stderr lẫn stdout.
        let claude = fake(
            dir.path(),
            &["echo boom: %* 1>&2", "echo %*", "exit /b 1"],
            &["echo \"boom: $*\" >&2", "echo \"$*\"", "exit 1"],
        );
        let err = register(&claude, TOKEN, 7777).await.unwrap_err();
        let msg = format!("{err:#}");
        assert!(msg.contains("boom"), "{msg}");
        assert!(msg.contains("Bearer ***"), "{msg}");
        assert!(!msg.contains(TOKEN), "{msg}");
        assert_eq!(calls(dir.path()), [expected_add()]);
    }
}
