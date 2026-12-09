//! Đăng nhập CLI của provider (`claude`, `agy`) qua pseudo-terminal (`portable-pty`)
//! ngay trong ứng dụng, không cần mở cửa sổ terminal ngoài.
//!
//! Trên Windows dùng ConPTY, hoàn toàn không bật cửa sổ `cmd`. Luồng đọc PTY
//! bóc mã ANSI, trích xuất URL OAuth (để UI hoặc trình duyệt mở), phát hiện lúc
//! đăng nhập xong hoặc lỗi để đóng PTY sạch sẽ.

use std::{
    collections::HashSet,
    io::{Read, Write},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use anyhow::{Context, Result};
use portable_pty::{CommandBuilder, PtySize, native_pty_system};
use serde::Serialize;

use crate::agents::{Provider, find_cli};

/// Sự kiện phát ra trong quá trình đăng nhập qua PTY.
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum LoginEvent {
    /// Đoạn văn bản đã bóc mã ANSI từ PTY.
    Output { provider: Provider, text: String },
    /// Phát hiện URL OAuth để mở trên trình duyệt hệ thống.
    Url { provider: Provider, url: String },
    /// Phiên đăng nhập đã kết thúc (thành công, lỗi, hoặc bị huỷ).
    Done {
        provider: Provider,
        success: bool,
        message: Option<String>,
    },
}

/// Phiên đăng nhập PTY đang chạy. Huỷ khi `Drop` để không sót tiến trình con.
pub struct LoginSession {
    writer: Arc<Mutex<Box<dyn Write + Send>>>,
    killer: Arc<Mutex<Option<Box<dyn portable_pty::ChildKiller + Send + Sync>>>>,
    cancelled: Arc<AtomicBool>,
    user_interacted: Arc<AtomicBool>,
}

impl LoginSession {
    /// Gửi dữ liệu nhập từ người dùng (ví dụ Enter, `/login`, lựa chọn, mã xác thực) vào PTY.
    pub fn send_input(&self, input: &str) -> Result<()> {
        self.user_interacted.store(true, Ordering::Relaxed);
        let mut w = self
            .writer
            .lock()
            .map_err(|_| anyhow::anyhow!("không khoá được luồng ghi PTY"))?;
        w.write_all(input.as_bytes())?;
        w.flush()?;
        Ok(())
    }

    /// Huỷ phiên đăng nhập và đóng tiến trình con.
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Relaxed);
        if let Ok(mut guard) = self.killer.lock()
            && let Some(mut k) = guard.take()
        {
            let _ = k.kill();
        }
    }
}

impl Drop for LoginSession {
    fn drop(&mut self) {
        self.cancel();
    }
}

/// Mở phiên đăng nhập tương tác headless qua PTY cho `provider`.
///
/// - Với `claude`: tự gửi `/login\r` sau khi CLI khởi động nếu chưa thấy URL OAuth.
/// - Với `agy`: chạy `agy` trong PTY để CLI tự mở luồng đăng nhập khi chưa có phiên.
pub fn start_login<F>(provider: Provider, on_event: F) -> Result<LoginSession>
where
    F: Fn(LoginEvent) + Send + Sync + 'static,
{
    let program = find_cli(provider).with_context(|| match provider {
        Provider::Claude => "không tìm thấy lệnh claude; hãy cài Claude Code rồi thử lại",
        Provider::Antigravity => "không tìm thấy lệnh agy; hãy cài Antigravity CLI rồi thử lại",
    })?;

    let launch = crate::cli_shim::resolve(&program);
    let pty_system = native_pty_system();
    let pair = pty_system
        .openpty(PtySize {
            rows: 30,
            // Đủ rộng để URL OAuth không bị ngắt dòng giữa chừng.
            cols: 160,
            pixel_width: 0,
            pixel_height: 0,
        })
        .context("không tạo được pseudo-terminal")?;

    let mut cmd = CommandBuilder::new(&launch.program);
    for arg in &launch.prefix {
        cmd.arg(arg);
    }
    cmd.env("TERM", "xterm-256color");

    let mut child = pair
        .slave
        .spawn_command(cmd)
        .with_context(|| format!("không khởi chạy được {}", program.display()))?;
    // Đóng đầu slave ngay sau khi spawn để reader nhận EOF khi tiến trình con thoát.
    drop(pair.slave);

    let killer = child.clone_killer();
    let reader = pair
        .master
        .try_clone_reader()
        .context("không mở được luồng đọc PTY")?;
    let writer = pair
        .master
        .take_writer()
        .context("không mở được luồng ghi PTY")?;

    let writer = Arc::new(Mutex::new(writer));
    let killer = Arc::new(Mutex::new(Some(killer)));
    let cancelled = Arc::new(AtomicBool::new(false));
    let user_interacted = Arc::new(AtomicBool::new(false));
    let on_event: Arc<dyn Fn(LoginEvent) + Send + Sync> = Arc::new(on_event);

    // Với Claude Code, tự gửi `/login\r` sau khi giao diện khởi động nếu chưa thấy URL OAuth.
    if provider == Provider::Claude {
        let w = writer.clone();
        let c = cancelled.clone();
        let u = user_interacted.clone();
        std::thread::Builder::new()
            .name("strix-login-claude-cmd".into())
            .spawn(move || {
                std::thread::sleep(Duration::from_millis(1400));
                if c.load(Ordering::Relaxed) || u.load(Ordering::Relaxed) {
                    return;
                }
                if let Ok(mut guard) = w.lock() {
                    let _ = guard.write_all(b"/login\r");
                    let _ = guard.flush();
                }
            })?;
    }

    // Luồng đọc output PTY và đợi tiến trình con kết thúc.
    let c_read = cancelled.clone();
    let k_read = killer.clone();
    let u_read = user_interacted.clone();
    std::thread::Builder::new()
        .name(format!("strix-login-{}", provider.app()))
        .spawn(move || {
            // Giữ master PTY sống suốt vòng đời đọc để ConPTY trên Windows không đóng sớm.
            let _master = pair.master;
            run_reader_loop(
                provider,
                reader,
                &mut *child,
                c_read,
                k_read,
                u_read,
                &*on_event,
            );
        })?;

    Ok(LoginSession {
        writer,
        killer,
        cancelled,
        user_interacted,
    })
}

fn run_reader_loop(
    provider: Provider,
    mut reader: Box<dyn Read + Send>,
    child: &mut dyn portable_pty::Child,
    cancelled: Arc<AtomicBool>,
    killer: Arc<Mutex<Option<Box<dyn portable_pty::ChildKiller + Send + Sync>>>>,
    user_interacted: Arc<AtomicBool>,
    on_event: &dyn Fn(LoginEvent),
) {
    let mut buf = [0u8; 4096];
    let mut seen_urls: HashSet<String> = HashSet::new();
    let mut recent_tail = String::new();
    let mut finished = false;
    let started = Instant::now();
    let max_duration = Duration::from_secs(10 * 60);

    loop {
        if cancelled.load(Ordering::Relaxed) {
            on_event(LoginEvent::Done {
                provider,
                success: false,
                message: Some("Đã huỷ đăng nhập.".into()),
            });
            finished = true;
            break;
        }
        if started.elapsed() > max_duration {
            if let Ok(mut guard) = killer.lock()
                && let Some(mut k) = guard.take()
            {
                let _ = k.kill();
            }
            on_event(LoginEvent::Done {
                provider,
                success: false,
                message: Some("Quá thời gian chờ đăng nhập.".into()),
            });
            finished = true;
            break;
        }

        match reader.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                let raw = String::from_utf8_lossy(&buf[..n]);
                let clean = strip_ansi(&raw);
                if clean.trim().is_empty() {
                    continue;
                }

                on_event(LoginEvent::Output {
                    provider,
                    text: clean.clone(),
                });

                recent_tail.push_str(&clean);
                if recent_tail.len() > 8192 {
                    let cut = recent_tail.len() - 4096;
                    let start = recent_tail.ceil_char_boundary(cut);
                    recent_tail.drain(..start);
                }

                if let Some(url) = extract_oauth_url(&recent_tail)
                    && seen_urls.insert(url.clone())
                {
                    // Đã có URL OAuth thì không cần tự gõ `/login` nữa.
                    user_interacted.store(true, Ordering::Relaxed);
                    on_event(LoginEvent::Url { provider, url });
                }

                if let Some(outcome) = detect_login_outcome(&recent_tail) {
                    match outcome {
                        LoginOutcome::Success => {
                            if let Ok(mut guard) = killer.lock()
                                && let Some(mut k) = guard.take()
                            {
                                let _ = k.kill();
                            }
                            on_event(LoginEvent::Done {
                                provider,
                                success: true,
                                message: None,
                            });
                            finished = true;
                            break;
                        }
                        LoginOutcome::Error(msg) => {
                            if let Ok(mut guard) = killer.lock()
                                && let Some(mut k) = guard.take()
                            {
                                let _ = k.kill();
                            }
                            on_event(LoginEvent::Done {
                                provider,
                                success: false,
                                message: Some(msg),
                            });
                            finished = true;
                            break;
                        }
                    }
                }
            }
            Err(_) => break,
        }
    }

    if !finished {
        let status = child.wait();
        let cancelled_now = cancelled.load(Ordering::Relaxed);
        if cancelled_now {
            on_event(LoginEvent::Done {
                provider,
                success: false,
                message: Some("Đã huỷ đăng nhập.".into()),
            });
        } else {
            match status {
                Ok(s) if s.success() => on_event(LoginEvent::Done {
                    provider,
                    success: true,
                    message: None,
                }),
                Ok(s) => {
                    let msg = last_nonempty_line(&recent_tail)
                        .unwrap_or_else(|| format!("CLI thoát với mã {}", s.exit_code()));
                    on_event(LoginEvent::Done {
                        provider,
                        success: false,
                        message: Some(msg),
                    });
                }
                Err(e) => on_event(LoginEvent::Done {
                    provider,
                    success: false,
                    message: Some(format!("Không đợi được CLI thoát: {e}")),
                }),
            }
        }
    } else {
        let _ = child.try_wait();
    }
}

fn last_nonempty_line(s: &str) -> Option<String> {
    s.lines()
        .rev()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .map(|l| l.chars().take(240).collect())
}

/// Loại bỏ mã điều khiển ANSI (CSI, OSC, ESC) và chuẩn hoá xuống dòng.
pub fn strip_ansi(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let bytes = raw.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == 0x1b {
            if i + 1 >= bytes.len() {
                break;
            }
            match bytes[i + 1] {
                // CSI: ESC [ ... <final byte 0x40..=0x7E>
                b'[' => {
                    i += 2;
                    while i < bytes.len() && !(0x40..=0x7E).contains(&bytes[i]) {
                        i += 1;
                    }
                    if i < bytes.len() {
                        i += 1;
                    }
                }
                // OSC: ESC ] ... (BEL hoặc ST = ESC \)
                b']' => {
                    i += 2;
                    while i < bytes.len() {
                        if bytes[i] == 0x07 {
                            i += 1;
                            break;
                        }
                        if bytes[i] == 0x1b && i + 1 < bytes.len() && bytes[i + 1] == b'\\' {
                            i += 2;
                            break;
                        }
                        i += 1;
                    }
                }
                // DCS / SOS / PM / APC: kết thúc bằng ST (ESC \)
                b'P' | b'X' | b'^' | b'_' => {
                    i += 2;
                    while i < bytes.len() {
                        if bytes[i] == 0x1b && i + 1 < bytes.len() && bytes[i + 1] == b'\\' {
                            i += 2;
                            break;
                        }
                        i += 1;
                    }
                }
                // Chuỗi ESC 2 byte khác.
                _ => {
                    i += 2;
                }
            }
            continue;
        }

        // Giải mã ký tự UTF-8 hợp lệ từ vị trí i.
        let ch = raw[i..].chars().next().unwrap();
        let ch_len = ch.len_utf8();
        i += ch_len;

        match ch {
            '\r' => {
                // `\r\n` gộp thành một `\n`; `\r` đơn lẻ cũng xuống dòng để không dính chữ.
                if bytes.get(i) != Some(&b'\n') {
                    out.push('\n');
                }
            }
            '\n' | '\t' => out.push(ch),
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    out
}

/// Trích xuất URL OAuth đầu tiên (hoặc mới nhất) trông giống luồng đăng nhập.
pub fn extract_oauth_url(text: &str) -> Option<String> {
    let mut found: Option<String> = None;
    for token in text.split_whitespace() {
        let Some(pos) = token.find("https://") else {
            continue;
        };
        let raw_url = &token[pos..];
        let trimmed = raw_url.trim_end_matches(|c: char| {
            matches!(
                c,
                ')' | ']' | '}' | '>' | ',' | '.' | ';' | '"' | '\'' | '`'
            )
        });
        if is_oauth_url(trimmed) {
            found = Some(trimmed.to_string());
        }
    }
    found
}

fn is_oauth_url(url: &str) -> bool {
    let lower = url.to_ascii_lowercase();
    if lower.contains("install.ps1") || lower.contains("install.sh") {
        return false;
    }
    lower.contains("oauth")
        || lower.contains("/login")
        || lower.contains("/auth")
        || lower.contains("authorize")
        || lower.contains("client_id=")
        || lower.starts_with("https://claude.ai/")
        || lower.starts_with("https://console.anthropic.com/")
        || lower.starts_with("https://platform.claude.com/")
        || lower.starts_with("https://accounts.google.com/")
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LoginOutcome {
    Success,
    Error(String),
}

/// Phát hiện dấu hiệu đăng nhập thành công hoặc thất bại rõ ràng từ output CLI.
pub fn detect_login_outcome(text: &str) -> Option<LoginOutcome> {
    let lower = text.to_ascii_lowercase();
    let success_markers = [
        "login successful",
        "successfully logged in",
        "logged in as",
        "authentication successful",
        "successfully authenticated",
        "you are now logged in",
        "signed in as",
    ];
    if success_markers.iter().any(|m| lower.contains(m)) {
        return Some(LoginOutcome::Success);
    }

    let error_markers = [
        "login failed",
        "authentication failed",
        "failed to authenticate",
        "oauth error",
    ];
    if error_markers.iter().any(|m| lower.contains(m)) {
        let msg = last_nonempty_line(text).unwrap_or_else(|| "Đăng nhập thất bại.".into());
        return Some(LoginOutcome::Error(msg));
    }

    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_ansi_csi_and_osc() {
        let raw = "\x1b[32mHello\x1b[0m \x1b]8;;https://claude.ai/oauth/authorize?code=1\x07Click\x1b]8;;\x1b\\\r\nWorld\x1b[?25l";
        assert_eq!(strip_ansi(raw), "Hello Click\nWorld");
    }

    #[test]
    fn extracts_claude_and_google_oauth_urls() {
        let out = "Open this URL in your browser:\n  https://claude.ai/oauth/authorize?client_id=abc&state=xyz.\n";
        assert_eq!(
            extract_oauth_url(out).as_deref(),
            Some("https://claude.ai/oauth/authorize?client_id=abc&state=xyz")
        );

        let agy_out = "Visit https://accounts.google.com/o/oauth2/v2/auth?client_id=123 to sign in.";
        assert_eq!(
            extract_oauth_url(agy_out).as_deref(),
            Some("https://accounts.google.com/o/oauth2/v2/auth?client_id=123")
        );

        let install = "Run irm https://antigravity.google/install.ps1 | iex";
        assert_eq!(extract_oauth_url(install), None);
    }

    #[test]
    fn detects_login_success_and_error() {
        assert_eq!(
            detect_login_outcome("✓ Login successful! Logged in as user@example.com"),
            Some(LoginOutcome::Success)
        );
        assert_eq!(
            detect_login_outcome("Successfully authenticated with Google."),
            Some(LoginOutcome::Success)
        );
        assert!(matches!(
            detect_login_outcome("Error: Authentication failed: invalid code"),
            Some(LoginOutcome::Error(_))
        ));
        assert_eq!(detect_login_outcome("Waiting for browser..."), None);
    }
}
