//! Sign in to provider CLIs (`claude`, `agy`, or `codex`) inside the app through a
//! pseudo-terminal provided by `portable-pty`.
//!
//! Windows uses ConPTY without opening a separate console. Each session has three threads.
//! - **reader** reads the PTY, joins UTF-8 and ANSI sequences split across chunks, extracts the
//!   OAuth URL, and detects input prompts and success or failure signals.
//! - **waiter** owns the child process, waits for it, and closes the PTY master so ConPTY
//!   signals EOF to the reader. It determines `Done` when the CLI exits on its own.
//! - **watchdog** enforces the timeout and emits `NeedsInput` after a long period of silence.
//!
//! `Shared::finish` emits `Done` exactly once and releases the session mutex before invoking
//! the callback so that the callback can drop `LoginSession` without deadlocking.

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

use crate::{
    agents::{Provider, find_cli},
    sync::lock_or_recover,
};

/// Event emitted during the registration process via PTY. `session` is the number assigned by the call
/// to distinguish the sessions.
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum LoginEvent {
    /// The text snipped the ANSI code from PTY.
    Output {
        provider: Provider,
        session: u64,
        text: String,
    },
    /// Find the OAuth URL to open in the system browser.
    Url {
        provider: Provider,
        session: u64,
        url: String,
    },
    /// The CLI is waiting for the user to paste the authentication code/URL callback from the browser (the UI is now a compact input cell, not opening the terminal).
    /// `optional = true` with a "paste code here if prompted" prompt.
    /// callback localhost, only code when the browser has the code); `false` when required to paste (Antigravity).
    /// Repeat each time the CLI asks again after a user enters (e.g. sends the wrong code).
    NeedsCode {
        provider: Provider,
        session: u64,
        optional: bool,
    },
    /// The CLI is waiting for the user to enter (prompt trust/theme/menu...) which Strix does not answer by itself: the UI should open the terminal.
    NeedsInput { provider: Provider, session: u64 },
    /// Login version is terminated (successful, error, or deleted).
    Done {
        provider: Provider,
        session: u64,
        success: bool,
        message: Option<String>,
    },
}

/// Select the time of the login session.
#[derive(Debug, Clone, Copy)]
pub struct LoginOptions {
    /// This is a deadline to kill the CLI and report failure.
    pub timeout: Duration,
    /// Wait time before opening the backup terminal for Claude and Antigravity.
    pub needs_input_after: Duration,
    /// Ask `claude auth status --json` to know if you're logged in (Claude only);
    /// `None` is based on CLI output only.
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

/// Time limit for one run of `claude auth status`.
const STATUS_PROBE_TIMEOUT: Duration = Duration::from_secs(15);

/// Prompt requests to paste the authentication code/callback URL from the browser after logging in OAuth.
/// The second flag is `optional`. The optional marker must stand before the mandatory marker with the prefix
/// (`"paste code here if prompted"` before `"paste code here"`)
const CODE_PROMPT_MARKERS: &[(&str, bool)] = &[
    ("paste code here if prompted", true),
    ("paste the authorization code", false),
    ("paste code here", false),
    ("enter the authorization code", false),
    ("enter authorization code", false),
];

/// Lowercase and drop all blank spaces.
/// The row is positioned at absolute position, so the output that has compressed the ANSI can be labeled "Doyoutrust":
/// Comparing markers on this shape so that they don't depend on white space.
fn squash(s: &str) -> String {
    s.chars()
        .filter(|c| !c.is_whitespace())
        .flat_map(char::to_lowercase)
        .collect()
}

/// `squashed` (the result of `squash`) contains no `marker`, neglecting white and flowers.
fn contains_loose(squashed: &str, marker: &str) -> bool {
    squashed.contains(&squash(marker))
}

/// Recognize the code prompt in `squashed` (result of `squash`). `Some(optional)` if matched.
fn detect_code_prompt(squashed: &str) -> Option<bool> {
    CODE_PROMPT_MARKERS
        .iter()
        .find(|(m, _)| contains_loose(squashed, m))
        .map(|&(_, optional)| optional)
}

/// Specify each provider for each login session, so as not to spread `match provider` throughout.
pub(super) struct LoginSpec {
    missing_cli: &'static str,
    /// Numerise the command line after the start command.
    args: &'static [&'static str],
    /// Additional environment for the CLI.
    env: &'static [(&'static str, &'static str)],
    /// The watchdog is broadcast `NeedsInput` when the CLI is silent too `needs_input_after`.
    open_terminal_when_silent: bool,
    /// Running away. `status_loop` (Question) `claude auth status`) to know when you're logged in.
    poll_claude_auth: bool,
}

pub(super) static CLAUDE_SPEC: LoginSpec = LoginSpec {
    missing_cli: "Could not find claude. Install Claude Code and try again",
    // `claude auth login` does not open the URL: there is no trusted dialog box (the home folder
    // is not trusted so you can ask again every time), do not type `/login` . CLI
    // in URL, "Paste code here if prompted >", then "Login successful. " and exit automatically.
    args: &["auth", "login"],
    env: &[],
    open_terminal_when_silent: true,
    poll_claude_auth: true,
};

pub(super) static ANTIGRAVITY_SPEC: LoginSpec = LoginSpec {
    missing_cli: "Could not find agy. Install the Antigravity CLI and try again",
    args: &["acp", "--login"],
    // The `agy acp --login` loop automatically opens a browser tab outside of the Strix; the Strix
    // automatically opens correctly once through the `openUrl` when capturing the OAuth URL from the output.
    env: &[("SSH_CONNECTION", "1")],
    open_terminal_when_silent: true,
    poll_claude_auth: false,
};

pub(super) static CODEX_SPEC: LoginSpec = LoginSpec {
    missing_cli: "Could not find codex. Install the Codex CLI and try again",
    args: &["login"],
    env: &[],
    // The Codex can be silent while initiating the browser log-in stream.
    open_terminal_when_silent: false,
    poll_claude_auth: false,
};

/// Prompt that Strix doesn't answer by itself: user input.
const INPUT_PROMPT_MARKERS: &[&str] = &[
    "one you trust",
    "do you trust",
    "trust the files",
    "choose the text style",
    "select login method",
    "press enter to continue",
    "(y/n)",
];

/// The common state between the streams of a session.
/// When you call `on_event`.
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
    /// The final output is pressed ANSI (to detect results and report errors).
    tail: Mutex<String>,
    /// Output has compressed ANSI since the last user input (`send_input`); prompt detection
    /// The code/entry patch only relies on this, so the CLI asks again after sending the wrong code is still recognized.
    /// And the old prompt didn't play back.
    since_input: Mutex<String>,
    /// Output since the actual login stream starts (URL, or user input),
    /// Avoid mismatching the "Logged in as"... line on the boot banner when Reconnect.
    outcome_tail: Mutex<String>,
    killer: Mutex<Option<Box<dyn ChildKiller + Send + Sync>>>,
    master: Mutex<Option<Box<dyn MasterPty + Send>>>,
    writer: Mutex<Option<Box<dyn Write + Send>>>,
}

impl Shared {
    /// A session whose CLI has just started and said nothing yet.
    fn new(
        provider: Provider,
        session: u64,
        on_event: Arc<dyn Fn(LoginEvent) + Send + Sync>,
        killer: Box<dyn ChildKiller + Send + Sync>,
        master: Box<dyn MasterPty + Send>,
        writer: Box<dyn Write + Send>,
    ) -> Self {
        Self {
            provider,
            spec: provider.login_spec(),
            session,
            on_event,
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
            master: Mutex::new(Some(master)),
            writer: Mutex::new(Some(writer)),
        }
    }

    fn emit(&self, ev: LoginEvent) {
        if !self.is_done() {
            (self.on_event)(ev);
        }
    }

    fn is_done(&self) -> bool {
        self.done.load(Ordering::SeqCst)
    }

    /// `Done` is correct once; the next calls do nothing.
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
        let killer = lock_or_recover(&self.killer, "login_killer").take();
        if let Some(mut k) = killer
            && let Err(error) = k.kill()
        {
            tracing::warn!(provider = self.provider.app(), %error, "Could not kill sign-in process");
        }
    }

    /// On ConPTY, this could block calls outside the mainstream.
    fn drop_master(&self) {
        let writer = lock_or_recover(&self.writer, "login_writer").take();
        drop(writer);
        let master = lock_or_recover(&self.master, "login_master").take();
        drop(master);
    }

    fn drop_master_async(self: &Arc<Self>) {
        let me = self.clone();
        if let Err(error) = std::thread::Builder::new()
            .name("strix-login-close".into())
            .spawn(move || me.drop_master())
        {
            tracing::warn!(provider = self.provider.app(), %error, "Could not start sign-in cleanup");
        }
    }

    fn write_input(&self, input: &str) -> Result<()> {
        let mut guard = lock_or_recover(&self.writer, "login_writer");
        let w = guard
            .as_mut()
            .ok_or_else(|| anyhow::anyhow!("The sign-in session has closed"))?;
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
        lock_or_recover(&self.tail, "login_tail").clone()
    }

    /// Finish with the readings from the output and then clear the process.
    fn finish_with_outcome(self: &Arc<Self>, outcome: LoginOutcome) {
        match outcome {
            LoginOutcome::Success => self.finish(true, None),
            LoginOutcome::Error(msg) => self.finish(false, Some(msg)),
        }
        self.kill_child();
        self.drop_master_async();
    }
}

/// The PTY log-in is running, and `Drop` is down so you don't miss the process.
pub struct LoginSession {
    id: u64,
    shared: Arc<Shared>,
}

impl LoginSession {
    /// Session identification number assigned by the caller.
    pub fn id(&self) -> u64 {
        self.id
    }

    /// `Done` has been played.
    pub fn is_finished(&self) -> bool {
        self.shared.is_done()
    }

    /// Send input data from the user (e.g. Enter, `/login`, selection, authentication code) to PTY.
    ///
    /// Each time the call opens a new "slide in": delete `since_input` and allow the playback of `NeedsCode`/
    /// `NeedsInput` if the CLI asks again.
    pub fn send_input(&self, input: &str) -> Result<()> {
        lock_or_recover(&self.shared.since_input, "login_since_input").clear();
        self.shared.needs_code_sent.store(false, Ordering::SeqCst);
        self.shared.needs_input_sent.store(false, Ordering::SeqCst);
        if !self.shared.user_interacted.swap(true, Ordering::SeqCst) {
            lock_or_recover(&self.shared.outcome_tail, "login_outcome_tail").clear();
        }
        self.shared.write_input(input)
    }

    /// Cancel the log-in session and shut down your process.
    /// No stream joins and no key holds when playing `Done`, so call from callback.
    pub fn cancel(&self) {
        let sh = &self.shared;
        if sh.is_done() {
            return;
        }
        sh.cancelled.store(true, Ordering::SeqCst);
        sh.finish(false, Some("Sign-in cancelled.".into()));
        sh.kill_child();
        sh.drop_master_async();
    }
}

impl Drop for LoginSession {
    fn drop(&mut self) {
        self.cancel();
    }
}

/// Open the headless interaction login session via PTY for `provider`.
///
/// - With `claude`: run `claude auth login` (no TUI, no trusted dialog box).
/// - With `agy`: run `agy acp --login` with `SSH_CONNECTION=1` to print the OAuth URL and wait for the code to paste, without turning on TUI or opening the matching tab itself.
/// - With `codex`: running `codex login`.
///
/// This call blocks: Claude sign-in first reads the current login status, for up to
/// `STATUS_PROBE_TIMEOUT`. Run it on a blocking thread from async code.
pub fn start_login<F>(provider: Provider, session: u64, on_event: F) -> Result<LoginSession>
where
    F: Fn(LoginEvent) + Send + Sync + 'static,
{
    let program = find_cli(provider).context(provider.login_spec().missing_cli)?;
    start_login_with(
        &program,
        provider,
        session,
        LoginOptions::default(),
        on_event,
    )
}

/// Like [`start_login`] but specify the program and time option (used for testing).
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
    // Capture the baseline before the CLI can update authentication state.
    let status_poll = login_status_baseline(program, provider.login_spec(), opts);
    let PtyCli {
        child,
        killer,
        master,
        reader,
        writer,
    } = spawn_on_pty(program, provider)?;
    let shared = Arc::new(Shared::new(
        provider,
        session,
        Arc::new(on_event),
        killer,
        master,
        writer,
    ));
    let session_handle = LoginSession {
        id: session,
        shared: shared.clone(),
    };

    // The reader notifies the "swing" by dropping `tx`; the waiter waits for `rx` maximum ~500 ms.
    let (tx, rx) = mpsc::channel::<()>();
    let started = Instant::now();

    spawn_session_thread(&shared, "read", move |sh| {
        reader_loop(&sh, reader);
        drop(tx);
    })
    .context("Could not start the PTY reader thread")?;
    spawn_session_thread(&shared, "wait", move |sh| waiter_loop(&sh, child, rx))
        .context("Could not start the CLI wait thread")?;
    spawn_session_thread(&shared, "dog", move |sh| watchdog_loop(&sh, opts, started))
        .context("Could not start the watchdog thread")?;
    if let Some((baseline, every)) = status_poll {
        let program = program.to_path_buf();
        spawn_session_thread(&shared, "status", move |sh| {
            status_loop(&sh, &program, &baseline, every);
        })
        .context("Could not start the sign-in status thread")?;
    }

    // If there is an error above, `session_handle` is dropped and `cancel` clears the process.
    Ok(session_handle)
}

/// The sign-in CLI running on a new pseudo-terminal, with the ends that a session uses.
struct PtyCli {
    child: Box<dyn portable_pty::Child + Send + Sync>,
    killer: Box<dyn ChildKiller + Send + Sync>,
    master: Box<dyn MasterPty + Send>,
    reader: Box<dyn Read + Send>,
    writer: Box<dyn Write + Send>,
}

fn spawn_on_pty(program: &Path, provider: Provider) -> Result<PtyCli> {
    let launch = crate::cli_shim::resolve(program);
    let pty_system = native_pty_system();
    let pair = pty_system
        .openpty(PtySize {
            rows: 30,
            // Too wide for a long OAuth URL (a few hundred characters) not to be interrupted by the CLI.
            cols: 512,
            pixel_width: 0,
            pixel_height: 0,
        })
        .context("Could not create a pseudo-terminal")?;

    let cmd = login_command(&launch, provider.login_spec());
    let mut child = pair
        .slave
        .spawn_command(cmd)
        .with_context(|| format!("Could not launch {}", program.display()))?;
    // Close the slave head immediately after spawn so the reader receives the EOF as the child progresses.
    drop(pair.slave);

    let killer = child.clone_killer();
    let reader = pair
        .master
        .try_clone_reader()
        .context("Could not open the PTY reader");
    let writer = pair
        .master
        .take_writer()
        .context("Could not open the PTY writer");
    let (reader, writer) = match (reader, writer) {
        (Ok(r), Ok(w)) => (r, w),
        (Err(e), _) | (_, Err(e)) => {
            let mut k = killer;
            if let Err(error) = k.kill() {
                tracing::warn!(provider = provider.app(), %error, "Could not kill sign-in process after PTY setup failed");
            }
            if let Err(error) = child.wait() {
                tracing::warn!(provider = provider.app(), %error, "Could not reap sign-in process");
            }
            return Err(e);
        }
    };
    Ok(PtyCli {
        child,
        killer,
        master: pair.master,
        reader,
        writer,
    })
}

/// Starts one of a session's threads, named after its role and the provider.
fn spawn_session_thread(
    shared: &Arc<Shared>,
    role: &str,
    body: impl FnOnce(Arc<Shared>) + Send + 'static,
) -> std::io::Result<()> {
    let sh = shared.clone();
    std::thread::Builder::new()
        .name(format!("strix-login-{role}-{}", shared.provider.app()))
        .spawn(move || body(sh))
        .map(drop)
}

fn login_status_baseline(
    program: &Path,
    spec: &LoginSpec,
    opts: LoginOptions,
) -> Option<(crate::agents::AuthStatus, Duration)> {
    match (spec.poll_claude_auth, opts.status_poll) {
        (true, Some(every)) => {
            match crate::agents::claude_auth_status_blocking(program, STATUS_PROBE_TIMEOUT) {
                Some(baseline) => Some((baseline, every)),
                None => {
                    tracing::debug!(
                        "Could not read Claude authentication status. Using CLI output"
                    );
                    None
                }
            }
        }
        _ => None,
    }
}

fn login_command(launch: &crate::cli_shim::Launch, spec: &LoginSpec) -> CommandBuilder {
    let mut cmd = CommandBuilder::new(&launch.program);
    for arg in &launch.prefix {
        cmd.arg(arg);
    }
    cmd.args(spec.args);
    for (k, v) in spec.env {
        cmd.env(k, v);
    }
    cmd.env("TERM", "xterm-256color");
    // Run in the home directory so that CLI doesn't ask "trust" a random project directory.
    if let Some(home) = dirs::home_dir() {
        cmd.cwd(home);
    }
    cmd
}

/// The byte string into the UTF-8 string, retaining the tail that is not enough byte for subsequent reading.
#[derive(Debug, Default)]
pub(crate) struct Utf8Carry {
    pending: Vec<u8>,
}

impl Utf8Carry {
    /// The `bytes` path into the remainder; the byte is wrong to U+FFFD, the tail is not enough to keep.
    pub(crate) fn push(&mut self, bytes: &[u8]) -> String {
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
                        // Not enough bytes: save it for next time.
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
            // port-pty activates INHERIT_CURSOR. ConPTY waits for
            // the pointer position before starting the CLI.
            if let Err(error) = sh.write_input("\x1b[1;1R") {
                tracing::warn!(provider = sh.provider.app(), %error, "Could not report initial PTY cursor position");
            }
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

        // Update the tail and get a copy to scan out.
        let tail = append_capped(&sh.tail, "login_tail", &clean);
        let outcome_tail = append_capped(&sh.outcome_tail, "login_outcome_tail", &clean);
        let since_input = append_capped(&sh.since_input, "login_since_input", &clean);

        // URL: link to OSC 8 (complete, credible) and the URL in the text is finished.
        let mut candidates = stripped.links;
        candidates.extend(extract_terminated_urls(&tail));
        for url in candidates {
            if is_oauth_url(&url) && seen_urls.insert(url.clone()) {
                if !sh.url_seen.swap(true, Ordering::SeqCst) {
                    lock_or_recover(&sh.outcome_tail, "login_outcome_tail").clear();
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

        // The obvious success result is always over; only match "logged in as"
        // / "signed in as" on the output after the login session has started.
        if let Some(outcome) = detect_login_outcome_scoped(&tail, &outcome_tail, login_started) {
            match outcome {
                LoginOutcome::Success => {
                    sh.finish_with_outcome(LoginOutcome::Success);
                    return;
                }
                // Error while the CLI is running: open the terminal for users to view and retry or disable.
                // Just check the current input error, so that the old error line left in
                // `tail` does not play back `NeedsInput` as soon as the user resends the code.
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

        // The following prompt only considers the output of the current input (from the last `send_input`).
        let squashed_input = squash(&since_input);

        // CLI requires authentication from the browser: the UI notification is currently encrypted, not opening the terminal.
        if let Some(optional) = detect_code_prompt(&squashed_input) {
            sh.needs_code_once(optional);
        }

        // Prompt that Strix doesn't answer by itself: the UI opens the terminal.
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

fn append_capped(buf: &Mutex<String>, name: &'static str, chunk: &str) -> String {
    let mut t = lock_or_recover(buf, name);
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
    // The process is cleared: remove the killer so that the wrong PID is not reused.
    drop(lock_or_recover(&sh.killer, "login_killer").take());
    // ConPTY indicates EOF to the reader when the master is closed.
    sh.drop_master();
    // The final output is best-effort. Closing the PTY may already have stopped the reader.
    let _ = reader_done.recv_timeout(Duration::from_millis(500));

    if sh.is_done() || sh.cancelled.load(Ordering::SeqCst) {
        return;
    }
    // Success score wins another zero.
    let tail = sh.tail_snapshot();
    if let Some(outcome) = detect_login_outcome(&tail) {
        sh.finish_with_outcome(outcome);
        return;
    }
    match status {
        Ok(s) if s.success() => sh.finish(true, None),
        Ok(s) => {
            let msg = last_nonempty_line(&tail)
                .unwrap_or_else(|| format!("CLI exited with code {}", s.exit_code()));
            sh.finish(false, Some(msg));
        }
        Err(e) => sh.finish(
            false,
            Some(format!("Could not wait for the CLI to exit: {e}")),
        ),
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
            // Shoot Done before kill so the waiter doesn't report "CLI escapes with code".
            sh.finish(false, Some("Sign-in timed out.".into()));
            sh.kill_child();
            sh.drop_master_async();
            return;
        }
        // A silent provider is normally `open_terminal_when_silent = false`.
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

/// Ask `claude auth status --json` by cycle. `baseline` takes before running CLI; with
/// Reconnect is compared to the first reading after the login stream starts (see [`is_new_login`]).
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
        // From not logged in to logged in: it's definitely a new log in.
        if !baseline.logged_in && now.logged_in {
            sh.finish_with_outcome(LoginOutcome::Success);
            return;
        }
        // Reconnect while in session: CLI that has just started can automatically renew the token
        // and exchange the `loginExpiresAt` that the user has not logged in again. So the
        // comparison mark is updated until the first reading of the SAU KHI log-in stream
        // starts (see URL, user log); the browser log-in cannot be completed in a cycle.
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

/// `now` status indicates that there is only one new login compared to `reference`: logged in
/// `reference` is not yet available, or `loginExpiresAt`'s deadline has changed.
pub(crate) fn is_new_login(
    reference: &crate::agents::AuthStatus,
    now: &crate::agents::AuthStatus,
) -> bool {
    now.logged_in && (!reference.logged_in || now.expires_at != reference.expires_at)
}

/// Sleep the `d` in each short beat; return the `false` if the session ends during that time.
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

mod terminal;
pub(crate) use terminal::*;

/// The URLs in the text are "finished" (with a white space following).
/// No white space left behind because you could get half.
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

/// Extract the last OAuth URL, completed, in the text (URL is located near the end of the text
/// without any blank spaces after which it cannot be returned).
#[cfg(test)]
pub(crate) fn extract_oauth_url(text: &str) -> Option<String> {
    extract_terminated_urls(text)
        .into_iter()
        .rfind(|u| is_oauth_url(u))
}

/// Host (real or subdomain) of known login services.
const OAUTH_HOSTS: &[&str] = &[
    "auth.openai.com",
    "claude.ai",
    "claude.com",
    "console.anthropic.com",
    "platform.claude.com",
    "accounts.google.com",
];

fn is_oauth_url(url: &str) -> bool {
    // It's just https.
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

    // Any host: typical OAuth parameter.
    let has_key = |name: &str| {
        query.split('&').any(|kv| {
            let key = kv.split('=').next().unwrap_or("");
            key.eq_ignore_ascii_case(name) && kv.contains('=')
        })
    };
    has_key("client_id") && (has_key("redirect_uri") || has_key("response_type"))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum LoginOutcome {
    Success,
    Error(String),
}

/// Detect clear signals of successful or failed logins from the CLI output.
pub(crate) fn detect_login_outcome(text: &str) -> Option<LoginOutcome> {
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
        let msg = last_nonempty_line(full_text).unwrap_or_else(|| "Sign-in failed.".into());
        return Some(LoginOutcome::Error(msg));
    }

    None
}

#[cfg(test)]
mod tests;
