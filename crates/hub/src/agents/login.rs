//! Đăng nhập CLI của provider (`claude`, `agy`, `codex`) qua pseudo-terminal (`portable-pty`)
//! ngay trong ứng dụng, không cần mở cửa sổ terminal ngoài.
//!
//! Trên Windows dùng ConPTY, hoàn toàn không bật cửa sổ `cmd`. Mỗi phiên có 3 luồng:
//! - **reader**: đọc PTY, ghép UTF-8/ANSI qua ranh giới chunk, trích URL OAuth, phát
//!   hiện prompt cần người dùng và dấu hiệu thành công/lỗi;
//! - **waiter**: sở hữu tiến trình con, `wait()` rồi đóng master (ConPTY chỉ báo EOF cho
//!   reader khi master bị đóng) và quyết định `Done` cho trường hợp CLI tự thoát;
//! - **watchdog**: giới hạn thời gian và phát `NeedsInput` khi CLI im lặng quá lâu.
//!
//! `Done` chỉ phát đúng một lần (`Shared::finish`) và không bao giờ phát khi đang giữ
//! mutex của phiên, nên callback có thể `drop` `LoginSession` mà không bị deadlock.

use std::{
    collections::HashSet,
    io::{Read, Write},
    path::Path,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};

use anyhow::{Context, Result};
use portable_pty::{ChildKiller, CommandBuilder, MasterPty, PtySize, native_pty_system};
use serde::Serialize;

use crate::agents::{Provider, find_cli};

/// Sự kiện phát ra trong quá trình đăng nhập qua PTY. `session` là số do bên gọi đặt
/// để phân biệt các phiên.
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum LoginEvent {
    /// Đoạn văn bản đã bóc mã ANSI từ PTY.
    Output {
        provider: Provider,
        session: u64,
        text: String,
    },
    /// Phát hiện URL OAuth để mở trên trình duyệt hệ thống.
    Url {
        provider: Provider,
        session: u64,
        url: String,
    },
    /// CLI đang chờ người dùng dán mã xác thực / URL callback từ trình duyệt (UI hiện ô nhập gọn, không mở terminal).
    /// `optional = true` với prompt kiểu "paste code here if prompted" (Claude: thường tự hoàn tất qua
    /// callback localhost, chỉ cần mã khi trình duyệt hiện mã); `false` khi bắt buộc dán (Antigravity).
    /// Phát lại mỗi khi CLI hỏi lại sau một lần người dùng nhập (ví dụ gửi sai mã).
    NeedsCode {
        provider: Provider,
        session: u64,
        optional: bool,
    },
    /// CLI đang chờ người dùng nhập (prompt trust/theme/menu...) mà Strix không tự trả lời: UI nên mở terminal.
    NeedsInput { provider: Provider, session: u64 },
    /// Phiên đăng nhập đã kết thúc (thành công, lỗi, hoặc bị huỷ).
    Done {
        provider: Provider,
        session: u64,
        success: bool,
        message: Option<String>,
    },
}

/// Tuỳ chọn thời gian của phiên đăng nhập.
#[derive(Debug, Clone, Copy)]
pub struct LoginOptions {
    /// Quá hạn này thì kill CLI và báo thất bại.
    pub timeout: Duration,
    /// Thời gian chờ trước khi mở terminal dự phòng cho Claude và Antigravity.
    pub needs_input_after: Duration,
    /// Chu kỳ hỏi `claude auth status --json` để biết đăng nhập xong (chỉ Claude);
    /// `None` thì chỉ dựa vào output của CLI.
    pub status_poll: Option<Duration>,
}

impl Default for LoginOptions {
    fn default() -> Self {
        Self {
            timeout: Duration::from_secs(10 * 60),
            needs_input_after: Duration::from_secs(8),
            status_poll: Some(Duration::from_secs(3)),
        }
    }
}

/// Giới hạn thời gian cho một lần chạy `claude auth status`.
const STATUS_PROBE_TIMEOUT: Duration = Duration::from_secs(15);

/// Prompt yêu cầu dán mã xác thực / URL callback từ trình duyệt sau khi đăng nhập OAuth.
/// Cờ thứ hai là `optional`. Marker optional phải đứng trước marker bắt buộc cùng tiền tố
/// (`"paste code here if prompted"` trước `"paste code here"`).
const CODE_PROMPT_MARKERS: &[(&str, bool)] = &[
    ("paste code here if prompted", true),
    ("paste the authorization code", false),
    ("paste code here", false),
    ("enter the authorization code", false),
    ("enter authorization code", false),
];

/// Lowercase và bỏ mọi khoảng trắng. ConPTY thường thay dấu cách bằng lệnh dời con trỏ và
/// xếp dòng bằng định vị tuyệt đối, nên output đã bóc ANSI có thể dính chữ ("Doyoutrust"):
/// so marker trên dạng này để không phụ thuộc khoảng trắng.
fn squash(s: &str) -> String {
    s.chars()
        .filter(|c| !c.is_whitespace())
        .flat_map(char::to_lowercase)
        .collect()
}

/// `squashed` (kết quả của `squash`) có chứa `marker` không, bỏ qua khoảng trắng và hoa/thường.
fn contains_loose(squashed: &str, marker: &str) -> bool {
    squashed.contains(&squash(marker))
}

/// Nhận diện prompt dán mã trong `squashed` (kết quả của `squash`). `Some(optional)` nếu khớp.
fn detect_code_prompt(squashed: &str) -> Option<bool> {
    CODE_PROMPT_MARKERS
        .iter()
        .find(|(m, _)| contains_loose(squashed, m))
        .map(|&(_, optional)| optional)
}

/// Mô tả riêng từng provider cho phiên đăng nhập, để không rải `match provider` khắp nơi.
struct LoginSpec {
    /// Tham số dòng lệnh thêm vào sau lệnh khởi chạy.
    args: &'static [&'static str],
    /// Biến môi trường thêm cho CLI.
    env: &'static [(&'static str, &'static str)],
    /// Watchdog được phát `NeedsInput` khi CLI im lặng quá `needs_input_after`.
    open_terminal_when_silent: bool,
    /// Có chạy `status_loop` (hỏi `claude auth status`) để biết đăng nhập xong.
    poll_claude_auth: bool,
}

static CLAUDE_SPEC: LoginSpec = LoginSpec {
    // `claude auth login` không mở TUI: không có hộp thoại tin cậy thư mục (thư mục home
    // không được lưu tin cậy nên TUI hỏi lại mỗi lần), không phải gõ `/login`. CLI in URL,
    // "Paste code here if prompted >", rồi "Login successful." và tự thoát.
    args: &["auth", "login"],
    env: &[],
    open_terminal_when_silent: true,
    poll_claude_auth: true,
};

static ANTIGRAVITY_SPEC: LoginSpec = LoginSpec {
    args: &["acp", "--login"],
    // Ngăn `agy acp --login` tự mở thêm một tab trình duyệt ngoài Strix; Strix tự mở
    // đúng một lần qua `openUrl` khi bắt được URL OAuth từ output.
    env: &[("SSH_CONNECTION", "1")],
    open_terminal_when_silent: true,
    poll_claude_auth: false,
};

static CODEX_SPEC: LoginSpec = LoginSpec {
    args: &["login"],
    env: &[],
    // Codex có thể im lặng trong lúc khởi động luồng đăng nhập bằng trình duyệt.
    open_terminal_when_silent: false,
    poll_claude_auth: false,
};

fn login_spec(p: Provider) -> &'static LoginSpec {
    match p {
        Provider::Claude => &CLAUDE_SPEC,
        Provider::Antigravity => &ANTIGRAVITY_SPEC,
        Provider::Codex => &CODEX_SPEC,
    }
}

/// Prompt mà Strix không tự trả lời: cần người dùng nhập.
const INPUT_PROMPT_MARKERS: &[&str] = &[
    "one you trust",
    "do you trust",
    "trust the files",
    "choose the text style",
    "select login method",
    "press enter to continue",
    "(y/n)",
];

/// Trạng thái dùng chung giữa các luồng của một phiên. Không có mutex nào được giữ
/// khi gọi `on_event`.
struct Shared {
    provider: Provider,
    spec: &'static LoginSpec,
    session: u64,
    on_event: Arc<dyn Fn(LoginEvent) + Send + Sync>,
    done: AtomicBool,
    cancelled: AtomicBool,
    user_interacted: AtomicBool,
    url_seen: AtomicBool,
    needs_code_sent: AtomicBool,
    needs_input_sent: AtomicBool,
    /// Đoạn cuối output đã bóc ANSI (cho phát hiện kết quả và thông báo lỗi).
    tail: Mutex<String>,
    /// Output đã bóc ANSI kể từ lần người dùng nhập gần nhất (`send_input`); phát hiện prompt
    /// dán mã / nhập liệu chỉ dựa vào đây, nên CLI hỏi lại sau khi gửi sai mã vẫn được nhận ra
    /// và prompt cũ không bị phát lại.
    since_input: Mutex<String>,
    /// Output kể từ khi luồng đăng nhập thực sự bắt đầu (URL, hoặc người dùng nhập),
    /// tránh khớp nhầm dòng "Logged in as ..." ở banner khởi động khi Reconnect.
    outcome_tail: Mutex<String>,
    killer: Mutex<Option<Box<dyn ChildKiller + Send + Sync>>>,
    master: Mutex<Option<Box<dyn MasterPty + Send>>>,
    writer: Mutex<Option<Box<dyn Write + Send>>>,
}

impl Shared {
    fn emit(&self, ev: LoginEvent) {
        if !self.is_done() {
            (self.on_event)(ev);
        }
    }

    fn is_done(&self) -> bool {
        self.done.load(Ordering::SeqCst)
    }

    /// Phát `Done` đúng một lần; các lần gọi sau không làm gì.
    fn finish(&self, success: bool, message: Option<String>) {
        if self.done.swap(true, Ordering::SeqCst) {
            return;
        }
        (self.on_event)(LoginEvent::Done {
            provider: self.provider,
            session: self.session,
            success,
            message,
        });
    }

    fn kill_child(&self) {
        let killer = self.killer.lock().ok().and_then(|mut g| g.take());
        if let Some(mut k) = killer {
            let _ = k.kill();
        }
    }

    /// Đóng writer rồi master. Trên ConPTY việc này có thể chặn nên gọi ngoài luồng chính.
    fn drop_master(&self) {
        let writer = self.writer.lock().ok().and_then(|mut g| g.take());
        drop(writer);
        let master = self.master.lock().ok().and_then(|mut g| g.take());
        drop(master);
    }

    fn drop_master_async(self: &Arc<Self>) {
        let me = self.clone();
        let _ = std::thread::Builder::new()
            .name("strix-login-close".into())
            .spawn(move || me.drop_master());
    }

    fn write_input(&self, input: &str) -> Result<()> {
        let mut guard = self
            .writer
            .lock()
            .map_err(|_| anyhow::anyhow!("không khoá được luồng ghi PTY"))?;
        let w = guard
            .as_mut()
            .ok_or_else(|| anyhow::anyhow!("phiên đăng nhập đã đóng"))?;
        w.write_all(input.as_bytes())?;
        w.flush()?;
        Ok(())
    }

    fn needs_code_once(&self, optional: bool) {
        if !self.needs_code_sent.swap(true, Ordering::SeqCst) {
            self.emit(LoginEvent::NeedsCode {
                provider: self.provider,
                session: self.session,
                optional,
            });
        }
    }

    fn needs_input_once(&self) {
        if !self.needs_input_sent.swap(true, Ordering::SeqCst) {
            self.emit(LoginEvent::NeedsInput {
                provider: self.provider,
                session: self.session,
            });
        }
    }

    fn tail_snapshot(&self) -> String {
        self.tail.lock().map(|t| t.clone()).unwrap_or_default()
    }

    /// Kết thúc theo kết quả đọc từ output rồi dọn tiến trình.
    fn finish_with_outcome(self: &Arc<Self>, outcome: LoginOutcome) {
        match outcome {
            LoginOutcome::Success => self.finish(true, None),
            LoginOutcome::Error(msg) => self.finish(false, Some(msg)),
        }
        self.kill_child();
        self.drop_master_async();
    }
}

/// Phiên đăng nhập PTY đang chạy. Huỷ khi `Drop` để không sót tiến trình con.
pub struct LoginSession {
    id: u64,
    shared: Arc<Shared>,
}

impl LoginSession {
    /// Số định danh phiên do bên gọi đặt.
    pub fn id(&self) -> u64 {
        self.id
    }

    /// `Done` đã được phát.
    pub fn is_finished(&self) -> bool {
        self.shared.is_done()
    }

    /// Gửi dữ liệu nhập từ người dùng (ví dụ Enter, `/login`, lựa chọn, mã xác thực) vào PTY.
    ///
    /// Mỗi lần gọi mở một "lượt nhập" mới: xoá `since_input` và cho phép phát lại `NeedsCode` /
    /// `NeedsInput` nếu CLI hỏi lại.
    pub fn send_input(&self, input: &str) -> Result<()> {
        if let Ok(mut si) = self.shared.since_input.lock() {
            si.clear();
        }
        self.shared.needs_code_sent.store(false, Ordering::SeqCst);
        self.shared.needs_input_sent.store(false, Ordering::SeqCst);
        if !self.shared.user_interacted.swap(true, Ordering::SeqCst)
            && let Ok(mut ot) = self.shared.outcome_tail.lock()
        {
            ot.clear();
        }
        self.shared.write_input(input)
    }

    /// Huỷ phiên đăng nhập và đóng tiến trình con. Không làm gì nếu đã kết thúc.
    /// Không join luồng nào và không giữ khoá khi phát `Done`, nên gọi được từ callback.
    pub fn cancel(&self) {
        let sh = &self.shared;
        if sh.is_done() {
            return;
        }
        sh.cancelled.store(true, Ordering::SeqCst);
        sh.finish(false, Some("Đã huỷ đăng nhập.".into()));
        sh.kill_child();
        sh.drop_master_async();
    }
}

impl Drop for LoginSession {
    fn drop(&mut self) {
        self.cancel();
    }
}

/// Mở phiên đăng nhập tương tác headless qua PTY cho `provider`.
///
/// - Với `claude`: chạy `claude auth login` (không TUI, không hộp thoại tin cậy thư mục).
/// - Với `agy`: chạy `agy acp --login` với `SSH_CONNECTION=1` để in URL OAuth và chờ dán mã, không bật TUI hay tự mở tab trùng.
/// - Với `codex`: chạy `codex login`.
pub fn start_login<F>(provider: Provider, session: u64, on_event: F) -> Result<LoginSession>
where
    F: Fn(LoginEvent) + Send + Sync + 'static,
{
    let program = find_cli(provider).with_context(|| match provider {
        Provider::Codex => "không tìm thấy lệnh codex; hãy cài Codex CLI rồi thử lại",
        Provider::Claude => "không tìm thấy lệnh claude; hãy cài Claude Code rồi thử lại",
        Provider::Antigravity => "không tìm thấy lệnh agy; hãy cài Antigravity CLI rồi thử lại",
    })?;
    start_login_with(
        &program,
        provider,
        session,
        LoginOptions::default(),
        on_event,
    )
}

/// Như [`start_login`] nhưng chỉ định chương trình và tuỳ chọn thời gian (dùng cho test).
pub fn start_login_with<F>(
    program: &Path,
    provider: Provider,
    session: u64,
    opts: LoginOptions,
    on_event: F,
) -> Result<LoginSession>
where
    F: Fn(LoginEvent) + Send + Sync + 'static,
{
    // Mốc trạng thái đăng nhập lấy TRƯỚC khi khởi chạy CLI, để mốc không lỡ chứa một lần
    // đăng nhập hay làm mới token xảy ra trong lúc CLI khởi động. Chặn tối đa
    // `STATUS_PROBE_TIMEOUT`, nên bên gọi async cần chạy hàm này trên luồng blocking.
    let spec = login_spec(provider);
    let status_poll = match (spec.poll_claude_auth, opts.status_poll) {
        (true, Some(every)) => {
            match crate::agents::claude_auth_status_blocking(program, STATUS_PROBE_TIMEOUT) {
                Some(baseline) => Some((baseline, every)),
                None => {
                    tracing::debug!("không đọc được claude auth status; chỉ dựa vào output của CLI");
                    None
                }
            }
        }
        _ => None,
    };

    let launch = crate::cli_shim::resolve(program);
    let pty_system = native_pty_system();
    let pair = pty_system
        .openpty(PtySize {
            rows: 30,
            // Rất rộng để URL OAuth dài (vài trăm ký tự) không bị CLI ngắt dòng giữa chừng.
            cols: 512,
            pixel_width: 0,
            pixel_height: 0,
        })
        .context("không tạo được pseudo-terminal")?;

    let mut cmd = CommandBuilder::new(&launch.program);
    for arg in &launch.prefix {
        cmd.arg(arg);
    }
    cmd.args(spec.args);
    for (k, v) in spec.env {
        cmd.env(k, v);
    }
    cmd.env("TERM", "xterm-256color");
    // Chạy ở thư mục home để CLI không hỏi "trust" một thư mục dự án ngẫu nhiên.
    if let Some(home) = dirs::home_dir() {
        cmd.cwd(home);
    }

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
        .context("không mở được luồng đọc PTY");
    let writer = pair
        .master
        .take_writer()
        .context("không mở được luồng ghi PTY");
    let (reader, writer) = match (reader, writer) {
        (Ok(r), Ok(w)) => (r, w),
        (Err(e), _) | (_, Err(e)) => {
            let mut k = killer;
            let _ = k.kill();
            let _ = child.wait();
            return Err(e);
        }
    };

    let shared = Arc::new(Shared {
        provider,
        spec,
        session,
        on_event: Arc::new(on_event),
        done: AtomicBool::new(false),
        cancelled: AtomicBool::new(false),
        user_interacted: AtomicBool::new(false),
        url_seen: AtomicBool::new(false),
        needs_code_sent: AtomicBool::new(false),
        needs_input_sent: AtomicBool::new(false),
        tail: Mutex::new(String::new()),
        since_input: Mutex::new(String::new()),
        outcome_tail: Mutex::new(String::new()),
        killer: Mutex::new(Some(killer)),
        master: Mutex::new(Some(pair.master)),
        writer: Mutex::new(Some(writer)),
    });
    let session_handle = LoginSession {
        id: session,
        shared: shared.clone(),
    };

    // Reader báo "xong" bằng cách drop `tx`; waiter chờ `rx` tối đa ~500 ms.
    let (tx, rx) = mpsc::channel::<()>();
    let started = Instant::now();
    let name = provider.app();

    let sh = shared.clone();
    std::thread::Builder::new()
        .name(format!("strix-login-read-{name}"))
        .spawn(move || {
            reader_loop(&sh, reader);
            drop(tx);
        })
        .context("không tạo được luồng đọc PTY")?;

    let sh = shared.clone();
    std::thread::Builder::new()
        .name(format!("strix-login-wait-{name}"))
        .spawn(move || waiter_loop(&sh, child, rx))
        .context("không tạo được luồng đợi CLI")?;

    let sh = shared.clone();
    std::thread::Builder::new()
        .name(format!("strix-login-dog-{name}"))
        .spawn(move || watchdog_loop(&sh, opts, started))
        .context("không tạo được luồng giám sát")?;

    if let Some((baseline, every)) = status_poll {
        let sh = shared.clone();
        let program = program.to_path_buf();
        std::thread::Builder::new()
            .name(format!("strix-login-status-{name}"))
            .spawn(move || status_loop(&sh, &program, &baseline, every))
            .context("không tạo được luồng hỏi trạng thái đăng nhập")?;
    }

    // Nếu có lỗi ở trên, `session_handle` bị drop và `cancel` dọn tiến trình.
    Ok(session_handle)
}

/// Gom byte thành chuỗi UTF-8, giữ lại phần đuôi chưa đủ byte cho lần đọc sau.
#[derive(Debug, Default)]
pub struct Utf8Carry {
    pending: Vec<u8>,
}

impl Utf8Carry {
    /// Nối `bytes` vào phần dư; byte sai thành U+FFFD, đuôi chưa đủ thì giữ lại.
    pub fn push(&mut self, bytes: &[u8]) -> String {
        self.pending.extend_from_slice(bytes);
        let mut out = String::new();
        let mut start = 0;
        loop {
            let rest = &self.pending[start..];
            match std::str::from_utf8(rest) {
                Ok(s) => {
                    out.push_str(s);
                    start = self.pending.len();
                    break;
                }
                Err(e) => {
                    let valid = e.valid_up_to();
                    out.push_str(&String::from_utf8_lossy(&rest[..valid]));
                    start += valid;
                    match e.error_len() {
                        Some(n) => {
                            out.push('\u{FFFD}');
                            start += n;
                        }
                        // Đuôi chưa đủ byte: giữ cho lần sau.
                        None => break,
                    }
                }
            }
        }
        self.pending.drain(..start);
        out
    }
}

fn reader_loop(sh: &Arc<Shared>, mut reader: Box<dyn Read + Send>) {
    let mut buf = [0u8; 4096];
    let mut utf8 = Utf8Carry::default();
    let mut ansi = AnsiStripper::default();
    let mut seen_urls: HashSet<String> = HashSet::new();
    let mut awaiting_initial_cursor = cfg!(windows);

    loop {
        if sh.is_done() {
            return;
        }
        let n = match reader.read(&mut buf) {
            Ok(0) | Err(_) => return,
            Ok(n) => n,
        };
        let text = utf8.push(&buf[..n]);
        let stripped = ansi.push(&text);
        if awaiting_initial_cursor && stripped.cursor_position_requested {
            // portable-pty bật INHERIT_CURSOR. ConPTY chờ vị trí con trỏ trước khi
            // khởi động CLI. Terminal mới của Strix bắt đầu ở hàng 1, cột 1.
            let _ = sh.write_input("\x1b[1;1R");
            awaiting_initial_cursor = false;
        }
        let clean = stripped.text;

        if !clean.is_empty() {
            sh.emit(LoginEvent::Output {
                provider: sh.provider,
                session: sh.session,
                text: clean.clone(),
            });
        }

        // Cập nhật đuôi rồi lấy bản sao để quét ngoài khoá.
        let tail = append_capped(&sh.tail, &clean);
        let outcome_tail = append_capped(&sh.outcome_tail, &clean);
        let since_input = append_capped(&sh.since_input, &clean);

        // URL: liên kết OSC 8 (đầy đủ, đáng tin) rồi URL trong văn bản đã kết thúc.
        let mut candidates = stripped.links;
        candidates.extend(extract_terminated_urls(&tail));
        for url in candidates {
            if is_oauth_url(&url) && seen_urls.insert(url.clone()) {
                if !sh.url_seen.swap(true, Ordering::SeqCst)
                    && let Ok(mut ot) = sh.outcome_tail.lock()
                {
                    ot.clear();
                }
                sh.emit(LoginEvent::Url {
                    provider: sh.provider,
                    session: sh.session,
                    url,
                });
            }
        }

        let login_started =
            sh.url_seen.load(Ordering::SeqCst) || sh.user_interacted.load(Ordering::SeqCst);

        // Kết quả thành công rõ ràng thì kết thúc luôn; chỉ khớp "logged in as" /
        // "signed in as" trên phần output sau khi phiên đăng nhập đã bắt đầu.
        if let Some(outcome) = detect_login_outcome_scoped(&tail, &outcome_tail, login_started) {
            match outcome {
                LoginOutcome::Success => {
                    sh.finish_with_outcome(LoginOutcome::Success);
                    return;
                }
                // Lỗi khi CLI còn chạy: mở terminal để người dùng xem và thử lại hoặc huỷ.
                // Chỉ xét lỗi trong lượt nhập hiện tại, để dòng lỗi cũ còn trong `tail` không
                // phát lại `NeedsInput` ngay sau khi người dùng gửi lại mã.
                LoginOutcome::Error(_)
                    if matches!(
                        detect_login_outcome(&since_input),
                        Some(LoginOutcome::Error(_))
                    ) =>
                {
                    sh.needs_input_once()
                }
                LoginOutcome::Error(_) => {}
            }
        }

        let url_seen = sh.url_seen.load(Ordering::SeqCst);

        // Các prompt dưới đây chỉ xét output của lượt nhập hiện tại (kể từ lần `send_input` gần nhất).
        let squashed_input = squash(&since_input);

        // CLI yêu cầu dán mã xác thực từ trình duyệt: báo UI hiện ô nhập mã gọn, không mở terminal.
        if let Some(optional) = detect_code_prompt(&squashed_input) {
            sh.needs_code_once(optional);
        }

        // Prompt mà Strix không tự trả lời: nhờ UI mở terminal.
        if !url_seen
            && !sh.needs_code_sent.load(Ordering::SeqCst)
            && INPUT_PROMPT_MARKERS
                .iter()
                .any(|m| contains_loose(&squashed_input, m))
        {
            sh.needs_input_once();
        }
    }
}

fn append_capped(buf: &Mutex<String>, chunk: &str) -> String {
    let Ok(mut t) = buf.lock() else {
        return String::new();
    };
    t.push_str(chunk);
    if t.len() > 8192 {
        let cut = t.len() - 4096;
        let start = t.ceil_char_boundary(cut);
        t.drain(..start);
    }
    t.clone()
}

fn waiter_loop(
    sh: &Arc<Shared>,
    mut child: Box<dyn portable_pty::Child + Send + Sync>,
    reader_done: mpsc::Receiver<()>,
) {
    let status = child.wait();
    // Tiến trình đã được thu dọn: bỏ killer để không kill nhầm PID được tái sử dụng.
    drop(sh.killer.lock().ok().and_then(|mut g| g.take()));
    // ConPTY chỉ báo EOF cho reader khi master bị đóng.
    sh.drop_master();
    // Cho reader một chút thời gian đọc nốt output cuối (vd "Login successful").
    let _ = reader_done.recv_timeout(Duration::from_millis(500));

    if sh.is_done() || sh.cancelled.load(Ordering::SeqCst) {
        return;
    }
    // Dấu hiệu thành công thắng mã thoát khác 0.
    let tail = sh.tail_snapshot();
    if let Some(outcome) = detect_login_outcome(&tail) {
        sh.finish_with_outcome(outcome);
        return;
    }
    match status {
        Ok(s) if s.success() => sh.finish(true, None),
        Ok(s) => {
            let msg = last_nonempty_line(&tail)
                .unwrap_or_else(|| format!("CLI thoát với mã {}", s.exit_code()));
            sh.finish(false, Some(msg));
        }
        Err(e) => sh.finish(false, Some(format!("Không đợi được CLI thoát: {e}"))),
    }
}

fn watchdog_loop(sh: &Arc<Shared>, opts: LoginOptions, started: Instant) {
    loop {
        std::thread::sleep(Duration::from_millis(200));
        if sh.is_done() {
            return;
        }
        let elapsed = started.elapsed();
        if elapsed > opts.timeout {
            // Phát Done trước khi kill để waiter không báo "CLI thoát với mã".
            sh.finish(false, Some("Quá thời gian chờ đăng nhập.".into()));
            sh.kill_child();
            sh.drop_master_async();
            return;
        }
        // Provider nào im lặng là bình thường thì `open_terminal_when_silent = false`.
        if sh.spec.open_terminal_when_silent
            && elapsed >= opts.needs_input_after
            && !sh.url_seen.load(Ordering::SeqCst)
            && !sh.needs_code_sent.load(Ordering::SeqCst)
            && !sh.user_interacted.load(Ordering::SeqCst)
        {
            sh.needs_input_once();
        }
    }
}

/// Hỏi `claude auth status --json` theo chu kỳ. `baseline` lấy trước khi chạy CLI; với
/// Reconnect thì so với lần đọc đầu tiên sau khi luồng đăng nhập bắt đầu (xem [`is_new_login`]).
fn status_loop(
    sh: &Arc<Shared>,
    program: &Path,
    baseline: &crate::agents::AuthStatus,
    every: Duration,
) {
    let mut reference = baseline.clone();
    let mut started_seen = false;
    loop {
        if !sleep_unless_done(sh, every) {
            return;
        }
        let Some(now) = crate::agents::claude_auth_status_blocking(program, STATUS_PROBE_TIMEOUT)
        else {
            continue;
        };
        if sh.is_done() {
            return;
        }
        let login_started =
            sh.url_seen.load(Ordering::SeqCst) || sh.user_interacted.load(Ordering::SeqCst);
        // Từ chưa đăng nhập sang đã đăng nhập: chắc chắn là lần đăng nhập mới.
        if !baseline.logged_in && now.logged_in {
            sh.finish_with_outcome(LoginOutcome::Success);
            return;
        }
        // Reconnect khi đang có phiên: CLI vừa khởi động có thể tự làm mới token và đổi
        // `loginExpiresAt` mà người dùng chưa đăng nhập lại. Vì vậy mốc so sánh được cập nhật
        // cho tới lần đọc đầu tiên SAU KHI luồng đăng nhập bắt đầu (thấy URL, người dùng
        // nhập); đăng nhập qua trình duyệt không thể xong trong một chu kỳ.
        if !started_seen {
            reference = now;
            started_seen = login_started;
            continue;
        }
        if is_new_login(&reference, &now) {
            sh.finish_with_outcome(LoginOutcome::Success);
            return;
        }
    }
}

/// Trạng thái `now` cho thấy vừa có một lần đăng nhập mới so với `reference`: đã đăng nhập
/// mà `reference` thì chưa, hoặc hạn phiên `loginExpiresAt` đổi.
pub fn is_new_login(reference: &crate::agents::AuthStatus, now: &crate::agents::AuthStatus) -> bool {
    now.logged_in && (!reference.logged_in || now.expires_at != reference.expires_at)
}

/// Ngủ `d` theo từng nhịp ngắn; trả về `false` nếu phiên kết thúc trong lúc đó.
fn sleep_unless_done(sh: &Shared, d: Duration) -> bool {
    let until = Instant::now() + d;
    while Instant::now() < until {
        if sh.is_done() {
            return false;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    !sh.is_done()
}

fn last_nonempty_line(s: &str) -> Option<String> {
    s.lines()
        .rev()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .map(|l| l.chars().take(240).collect())
}

/// Kết quả một lần `AnsiStripper::push`.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Stripped {
    /// Văn bản đã bóc mã điều khiển.
    pub text: String,
    /// URI (không rỗng) của các liên kết OSC 8 hoàn chỉnh trong lần push này.
    pub links: Vec<String>,
    /// Terminal nhận được truy vấn vị trí con trỏ (CSI 6 n).
    pub cursor_position_requested: bool,
}

/// Bóc mã ANSI (CSI, OSC, ESC...) và chuẩn hoá xuống dòng, giữ trạng thái giữa các lần
/// `push` để chuỗi escape bị cắt ngang chunk vẫn được xử lý đúng.
#[derive(Debug, Default)]
pub struct AnsiStripper {
    /// Chuỗi escape dang dở ở cuối lần push trước (bắt đầu bằng ESC).
    pending: String,
    /// Vừa gặp `\r`: bỏ `\n` ngay sau để `\r\n` chỉ thành một xuống dòng.
    skip_lf: bool,
}

/// Ngưỡng bỏ một chuỗi escape không bao giờ kết thúc.
const MAX_PENDING_ESCAPE: usize = 16 * 1024;

impl AnsiStripper {
    pub fn push(&mut self, s: &str) -> Stripped {
        let mut input = std::mem::take(&mut self.pending);
        input.push_str(s);
        let raw = input.as_str();
        let bytes = raw.as_bytes();
        let mut out = Stripped::default();
        let mut i = 0;

        while i < bytes.len() {
            if bytes[i] == 0x1b {
                match parse_escape(raw, i) {
                    Escape::Incomplete => {
                        if bytes.len() - i > MAX_PENDING_ESCAPE {
                            i = bytes.len();
                        } else {
                            self.pending = raw[i..].to_string();
                            return out;
                        }
                    }
                    Escape::Done { end, link } => {
                        let seq = &raw[i..end];
                        out.cursor_position_requested |= seq == "\x1b[6n";
                        // ConPTY vẽ khoảng trắng bằng CSI n C (dời con trỏ sang phải): giữ thành
                        // dấu cách để chữ không dính liền.
                        if let Some(n) = cursor_forward_cols(seq) {
                            out.text.extend(std::iter::repeat_n(' ', n));
                            self.skip_lf = false;
                        }
                        if let Some(l) = link {
                            out.links.push(l);
                        }
                        i = end;
                    }
                }
                continue;
            }

            let ch = raw[i..].chars().next().unwrap();
            i += ch.len_utf8();
            match ch {
                '\r' => {
                    out.text.push('\n');
                    self.skip_lf = true;
                    continue;
                }
                '\n' => {
                    if !self.skip_lf {
                        out.text.push('\n');
                    }
                }
                '\t' => out.text.push(ch),
                c if c.is_control() => {}
                c => out.text.push(c),
            }
            self.skip_lf = false;
        }
        out
    }
}

/// Số cột của lệnh dời con trỏ sang phải (`ESC [ n C`, mặc định 1), giới hạn để chuỗi
/// escape lạ không sinh quá nhiều dấu cách. `None` nếu không phải lệnh này.
fn cursor_forward_cols(seq: &str) -> Option<usize> {
    let params = seq.strip_prefix("\x1b[")?.strip_suffix('C')?;
    if params.is_empty() {
        return Some(1);
    }
    if !params.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Some(params.parse::<usize>().unwrap_or(1).clamp(1, 256))
}

enum Escape {
    /// Chưa đủ dữ liệu: chờ lần push sau.
    Incomplete,
    /// Escape hoàn chỉnh kết thúc tại `end`; `link` là URI OSC 8 nếu có.
    Done { end: usize, link: Option<String> },
}

/// Phân tích một chuỗi escape bắt đầu tại `start` (`raw[start] == ESC`).
fn parse_escape(raw: &str, start: usize) -> Escape {
    let bytes = raw.as_bytes();
    let Some(&kind) = bytes.get(start + 1) else {
        return Escape::Incomplete;
    };
    let body = start + 2;
    match kind {
        // CSI: ESC [ ... <final byte 0x40..=0x7E>
        b'[' => match bytes[body..].iter().position(|b| (0x40..=0x7E).contains(b)) {
            Some(p) => Escape::Done {
                end: body + p + 1,
                link: None,
            },
            None => Escape::Incomplete,
        },
        // OSC: ESC ] ... (BEL hoặc ST = ESC \)
        b']' => {
            let mut j = body;
            while j < bytes.len() {
                if bytes[j] == 0x07 {
                    return osc_done(&raw[body..j], j + 1);
                }
                if bytes[j] == 0x1b && j + 1 < bytes.len() && bytes[j + 1] == b'\\' {
                    return osc_done(&raw[body..j], j + 2);
                }
                j += 1;
            }
            Escape::Incomplete
        }
        // DCS / SOS / PM / APC: kết thúc bằng ST (ESC \)
        b'P' | b'X' | b'^' | b'_' => {
            let mut j = body;
            while j < bytes.len() {
                if bytes[j] == 0x1b && j + 1 < bytes.len() && bytes[j + 1] == b'\\' {
                    return Escape::Done {
                        end: j + 2,
                        link: None,
                    };
                }
                j += 1;
            }
            Escape::Incomplete
        }
        // Chọn bảng ký tự và tương tự: ESC ( B ... (3 byte).
        b'(' | b')' | b'*' | b'+' | b'#' => {
            if body < bytes.len() {
                // Byte thứ ba thường là ASCII; nếu không thì chỉ bỏ ESC + byte đầu.
                let end = if bytes[body] < 0x80 { body + 1 } else { body };
                Escape::Done { end, link: None }
            } else {
                Escape::Incomplete
            }
        }
        // Ký tự không phải ASCII: chỉ bỏ ESC để không cắt giữa ký tự UTF-8.
        b if b >= 0x80 => Escape::Done {
            end: start + 1,
            link: None,
        },
        // Chuỗi ESC 2 byte khác.
        _ => Escape::Done {
            end: body,
            link: None,
        },
    }
}

/// Nội dung OSC `content`; nếu là OSC 8 (`8;params;URI`) thì lấy URI không rỗng.
fn osc_done(content: &str, end: usize) -> Escape {
    let link = content
        .strip_prefix("8;")
        .and_then(|rest| rest.split_once(';'))
        .map(|(_, uri)| uri.trim())
        .filter(|uri| !uri.is_empty())
        .map(str::to_string);
    Escape::Done { end, link }
}

/// Loại bỏ mã điều khiển ANSI (CSI, OSC, ESC) và chuẩn hoá xuống dòng.
pub fn strip_ansi(raw: &str) -> String {
    AnsiStripper::default().push(raw).text
}

/// Các URL trong văn bản đã "kết thúc" (có khoảng trắng theo sau). Token cuối cùng
/// mà không có khoảng trắng phía sau bị bỏ vì có thể mới nhận được một nửa.
fn terminated_tokens(text: &str) -> impl Iterator<Item = &str> {
    let complete = match text.rfind(char::is_whitespace) {
        Some(p) => &text[..p],
        None => "",
    };
    complete.split_whitespace()
}

fn extract_terminated_urls(text: &str) -> Vec<String> {
    terminated_tokens(text)
        .filter_map(|token| {
            let pos = token.find("https://")?;
            let trimmed = token[pos..].trim_end_matches(|c: char| {
                matches!(
                    c,
                    ')' | ']' | '}' | '>' | ',' | '.' | ';' | '"' | '\'' | '`'
                )
            });
            Some(trimmed.to_string())
        })
        .collect()
}

/// Trích xuất URL OAuth cuối cùng, đã kết thúc, trong văn bản (URL nằm sát cuối văn bản
/// mà không có khoảng trắng theo sau không được trả về).
pub fn extract_oauth_url(text: &str) -> Option<String> {
    extract_terminated_urls(text)
        .into_iter()
        .rfind(|u| is_oauth_url(u))
}

/// Host (đúng hoặc subdomain) của các dịch vụ đăng nhập đã biết.
const OAUTH_HOSTS: &[&str] = &[
    "auth.openai.com",
    "claude.ai",
    "claude.com",
    "console.anthropic.com",
    "platform.claude.com",
    "accounts.google.com",
];

fn is_oauth_url(url: &str) -> bool {
    // Chỉ https.
    let Some(rest) = url
        .get(..8)
        .filter(|p| p.eq_ignore_ascii_case("https://"))
        .map(|_| &url[8..])
    else {
        return false;
    };
    let auth_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let (authority, after) = rest.split_at(auth_end);
    if authority.contains('@') {
        return false;
    }
    let host = authority
        .split(':')
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    if host.is_empty() {
        return false;
    }

    let after = after.split('#').next().unwrap_or("");
    let (path, query) = match after.split_once('?') {
        Some((p, q)) => (p, q),
        None => (after, ""),
    };
    let path = path.to_ascii_lowercase();
    if path.contains("install.ps1") || path.contains("install.sh") {
        return false;
    }

    let known_host = OAUTH_HOSTS
        .iter()
        .any(|d| host == *d || host.ends_with(&format!(".{d}")));
    if known_host && (path.contains("oauth") || path.contains("authorize")) {
        return true;
    }

    // Host bất kỳ: tham số OAuth điển hình.
    let has_key = |name: &str| {
        query.split('&').any(|kv| {
            let key = kv.split('=').next().unwrap_or("");
            key.eq_ignore_ascii_case(name) && kv.contains('=')
        })
    };
    has_key("client_id") && (has_key("redirect_uri") || has_key("response_type"))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LoginOutcome {
    Success,
    Error(String),
}

/// Phát hiện dấu hiệu đăng nhập thành công hoặc thất bại rõ ràng từ output CLI.
pub fn detect_login_outcome(text: &str) -> Option<LoginOutcome> {
    detect_login_outcome_scoped(text, text, true)
}

fn detect_login_outcome_scoped(
    full_text: &str,
    post_login_text: &str,
    login_started: bool,
) -> Option<LoginOutcome> {
    let lower_full = full_text.to_ascii_lowercase();
    let explicit_success = [
        "login successful",
        "successfully logged in",
        "authentication successful",
        "successfully authenticated",
        "you are now logged in",
    ];
    if explicit_success.iter().any(|m| lower_full.contains(m)) {
        return Some(LoginOutcome::Success);
    }

    if login_started {
        let lower_post = post_login_text.to_ascii_lowercase();
        let status_success = ["logged in as", "signed in as"];
        if status_success.iter().any(|m| lower_post.contains(m)) {
            return Some(LoginOutcome::Success);
        }
    }

    let error_markers = [
        "login failed",
        "authentication failed",
        "failed to authenticate",
        "oauth error",
    ];
    if error_markers.iter().any(|m| lower_full.contains(m)) {
        let msg = last_nonempty_line(full_text).unwrap_or_else(|| "Đăng nhập thất bại.".into());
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
    fn ansi_stripper_handles_split_csi() {
        let mut s = AnsiStripper::default();
        let a = s.push("Hi \x1b[3");
        let b = s.push("2mgreen\x1b");
        let c = s.push("[0m!");
        assert_eq!(format!("{}{}{}", a.text, b.text, c.text), "Hi green!");
    }

    #[test]
    fn detects_split_cursor_position_query() {
        let mut ansi = AnsiStripper::default();
        assert!(!ansi.push("\x1b[6").cursor_position_requested);
        let output = ansi.push("nReady\x1b[0m");
        assert!(output.cursor_position_requested);
        assert_eq!(output.text, "Ready");
        assert!(!ansi.push("6n").cursor_position_requested);
    }

    #[test]
    fn ansi_stripper_handles_split_osc_and_captures_link() {
        let mut s = AnsiStripper::default();
        let a = s.push("A\x1b]8;;https://claude.ai/oauth/auth");
        assert_eq!(a.text, "A");
        assert!(a.links.is_empty());
        let b = s.push("orize?x=1\x1b");
        assert!(b.links.is_empty());
        let c = s.push("\\link text\x1b]8;;\x1b\\B");
        assert_eq!(c.text, "link textB");
        assert_eq!(c.links, vec!["https://claude.ai/oauth/authorize?x=1"]);
    }

    #[test]
    fn ansi_stripper_captures_osc8_with_params_and_bel() {
        let mut s = AnsiStripper::default();
        let r = s.push("\x1b]8;id=1;https://example.com/a\x07x\x1b]8;;\x07");
        assert_eq!(r.text, "x");
        assert_eq!(r.links, vec!["https://example.com/a"]);
    }

    #[test]
    fn ansi_stripper_crlf_across_pushes() {
        let mut s = AnsiStripper::default();
        let a = s.push("a\r");
        let b = s.push("\nb");
        assert_eq!(format!("{}{}", a.text, b.text), "a\nb");
    }

    #[test]
    fn ansi_stripper_survives_escape_before_multibyte() {
        assert_eq!(strip_ansi("\x1bé!"), "é!");
    }

    #[test]
    fn utf8_carry_joins_split_char() {
        let bytes = "đăng nhập ✓".as_bytes();
        let mut c = Utf8Carry::default();
        let mut out = String::new();
        for b in bytes {
            out.push_str(&c.push(std::slice::from_ref(b)));
        }
        assert_eq!(out, "đăng nhập ✓");

        let mut c = Utf8Carry::default();
        let mut out = c.push(&bytes[..1]);
        out.push_str(&c.push(&bytes[1..]));
        assert_eq!(out, "đăng nhập ✓");
    }

    #[test]
    fn utf8_carry_replaces_invalid_bytes() {
        let mut c = Utf8Carry::default();
        assert_eq!(c.push(b"a\xFFb"), "a\u{FFFD}b");
        // Đuôi dở dang giữ lại, không thành U+FFFD.
        assert_eq!(c.push(&[0xE2, 0x9C]), "");
        assert_eq!(c.push(&[0x93]), "✓");
    }

    #[test]
    fn extracts_claude_and_google_oauth_urls() {
        let out = "Open this URL in your browser:\n  https://claude.ai/oauth/authorize?client_id=abc&state=xyz.\n";
        assert_eq!(
            extract_oauth_url(out).as_deref(),
            Some("https://claude.ai/oauth/authorize?client_id=abc&state=xyz")
        );

        let agy_out =
            "Visit https://accounts.google.com/o/oauth2/v2/auth?client_id=123 to sign in.";
        assert_eq!(
            extract_oauth_url(agy_out).as_deref(),
            Some("https://accounts.google.com/o/oauth2/v2/auth?client_id=123")
        );

        let install = "Run irm https://antigravity.google/install.ps1 | iex";
        assert_eq!(extract_oauth_url(install), None);
    }

    #[test]
    fn unterminated_url_is_not_extracted() {
        let half = "Open: https://claude.ai/oauth/authorize?client_id=abc&sta";
        assert_eq!(extract_oauth_url(half), None);
        let full = format!("{half}te=1\n");
        assert_eq!(
            extract_oauth_url(&full).as_deref(),
            Some("https://claude.ai/oauth/authorize?client_id=abc&state=1")
        );
    }

    #[test]
    fn oauth_url_filter_is_narrow() {
        assert!(!is_oauth_url("https://claude.ai/settings"));
        assert!(!is_oauth_url("https://example.com/authentication"));
        assert!(!is_oauth_url("https://example.com/login"));
        assert!(!is_oauth_url(
            "http://claude.ai/oauth/authorize?client_id=a"
        ));
        assert!(!is_oauth_url("https://claude.ai.evil.com/oauth/authorize"));
        assert!(!is_oauth_url("https://claude.ai/install.sh"));
        assert!(is_oauth_url(
            "https://accounts.google.com/o/oauth2/v2/auth?client_id=123"
        ));
        assert!(is_oauth_url(
            "https://example.com/x?client_id=1&response_type=code"
        ));
        assert!(!is_oauth_url("https://example.com/x?client_id=1"));

        let long = format!(
            "https://claude.ai/oauth/authorize?code=true&client_id=9d1c250a-e61b-44d9-88ed-5944d1962f5e&response_type=code&redirect_uri=https%3A%2F%2Fconsole.anthropic.com%2Foauth%2Fcode%2Fcallback&scope=org%3Acreate_api_key+user%3Aprofile+user%3Ainference&code_challenge={}&code_challenge_method=S256&state={}",
            "a".repeat(43),
            "b".repeat(43)
        );
        assert!(long.len() > 300);
        assert!(is_oauth_url(&long));
    }

    #[test]
    fn detect_code_prompt_distinguishes_optional() {
        let detect = |s: &str| detect_code_prompt(&squash(s));
        assert_eq!(detect("Paste code here if prompted >"), Some(true));
        assert_eq!(
            detect(
                "Then paste the authorization code, or the full URL of the page, and press Enter:"
            ),
            Some(false)
        );
        assert_eq!(detect("paste code here:"), Some(false));
        assert_eq!(detect("waiting for browser..."), None);
        // Output ConPTY dính chữ vẫn nhận ra.
        assert_eq!(detect("Pastecodehereifprompted>"), Some(true));
    }

    #[test]
    fn cursor_forward_becomes_spaces() {
        assert_eq!(strip_ansi("Do\x1b[1Cyou\x1b[Ctrust\x1b[3Cit"), "Do you trust   it");
        // Tham số lạ (không phải số) không sinh dấu cách.
        assert_eq!(strip_ansi("a\x1b[?1Cb"), "ab");
        // Giới hạn số dấu cách.
        assert_eq!(strip_ansi("\x1b[99999C").len(), 256);
    }

    #[test]
    fn input_prompt_markers_match_glued_conpty_output() {
        // Hộp thoại tin cậy thư mục của Claude TUI (output ConPTY thật, dính chữ).
        let glued = squash(
            "Accessingworkspace:C:\\Users\\userQuicksafetycheck:Isthisaprojectyoucreated\
             oroneyoutrust?❯No,exitYes,Itrustthisfolderentertoconfirm·esctocancel",
        );
        assert!(INPUT_PROMPT_MARKERS.iter().any(|m| contains_loose(&glued, m)));
        assert!(contains_loose(&squash("PressEnterto continue"), "press enter to continue"));
        assert!(!INPUT_PROMPT_MARKERS
            .iter()
            .any(|m| contains_loose(&squash("Opening browser to sign in…"), m)));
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
