//! Test the PTY login session with a fake CLI (shell script).
#![cfg(unix)]
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::too_many_lines,
    clippy::disallowed_methods,
    reason = "a test may panic, lock directly and run one long scenario"
)]

use std::{
    os::unix::fs::PermissionsExt,
    path::PathBuf,
    sync::mpsc::{self, Receiver},
    time::{Duration, Instant},
};

use strix::{
    agents::Provider,
    login::{LoginEvent, LoginOptions, LoginSession, start_login_with},
};

const SESSION: u64 = 42;

fn script(dir: &tempfile::TempDir, body: &str) -> PathBuf {
    let path = dir.path().join("fake-cli.sh");
    std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    path
}

fn opts() -> LoginOptions {
    LoginOptions {
        timeout: Duration::from_secs(60),
        needs_input_after: Duration::from_secs(60),
        status_poll: None,
    }
}

fn start(
    provider: Provider,
    body: &str,
    opts: LoginOptions,
) -> (tempfile::TempDir, LoginSession, Receiver<LoginEvent>) {
    let dir = tempfile::tempdir().unwrap();
    let prog = script(&dir, body);
    let (tx, rx) = mpsc::channel();
    let session = start_login_with(&prog, provider, SESSION, opts, move |ev| {
        let _ = tx.send(ev);
    })
    .unwrap();
    (dir, session, rx)
}

fn session_of(ev: &LoginEvent) -> u64 {
    match ev {
        LoginEvent::Output { session, .. }
        | LoginEvent::Url { session, .. }
        | LoginEvent::NeedsCode { session, .. }
        | LoginEvent::NeedsInput { session, .. }
        | LoginEvent::Done { session, .. } => *session,
    }
}

/// Read the event until you meet `Done` (return of all events, including Done) or overdue.
fn collect_until_done(rx: &Receiver<LoginEvent>, limit: Duration) -> Vec<LoginEvent> {
    let start = Instant::now();
    let mut evs = Vec::new();
    while let Some(left) = limit.checked_sub(start.elapsed()) {
        match rx.recv_timeout(left) {
            Ok(ev) => {
                assert_eq!(session_of(&ev), SESSION);
                let done = matches!(ev, LoginEvent::Done { .. });
                evs.push(ev);
                if done {
                    return evs;
                }
            }
            Err(_) => break,
        }
    }
    panic!("No Done event within {limit:?}. Events: {evs:?}");
}

fn done_of(evs: &[LoginEvent]) -> (bool, Option<String>) {
    match evs.last() {
        Some(LoginEvent::Done {
            success, message, ..
        }) => (*success, message.clone()),
        other => panic!("Expected Done as the final event, got {other:?}"),
    }
}

#[test]
fn claude_happy_path_url_then_success() {
    let url = "https://claude.ai/oauth/authorize?client_id=abc&response_type=code&state=s1";
    let body = format!(
        r#"if [ "$1" = auth ] && [ "$2" = login ]; then :; else echo "args sai: $*"; exit 1; fi
printf '\033]8;;{url}\033\\Sign in\033]8;;\033\\\n'
sleep 0.3
echo "Login successful"
sleep 30"#
    );
    let (_d, session, rx) = start(Provider::Claude, &body, opts());
    let t = Instant::now();
    let evs = collect_until_done(&rx, Duration::from_secs(10));
    assert!(
        t.elapsed() < Duration::from_secs(8),
        "Done should arrive promptly"
    );

    let url_pos = evs
        .iter()
        .position(|e| matches!(e, LoginEvent::Url { url: u, .. } if u == url))
        .unwrap_or_else(|| panic!("Missing Url: {evs:?}"));
    assert!(url_pos < evs.len() - 1, "Url must precede Done: {evs:?}");
    assert_eq!(done_of(&evs), (true, None));

    // Done only once, even after cancel.
    session.cancel();
    assert!(session.is_finished());
    std::thread::sleep(Duration::from_millis(800));
    assert!(
        rx.try_iter().all(|e| !matches!(e, LoginEvent::Done { .. })),
        "Done was emitted more than once"
    );
}

#[test]
fn cancel_emits_done_failure() {
    let (_d, session, rx) = start(Provider::Claude, "sleep 30", opts());
    assert_eq!(session.id(), SESSION);
    std::thread::sleep(Duration::from_millis(300));
    session.cancel();
    let evs = collect_until_done(&rx, Duration::from_secs(2));
    let (ok, msg) = done_of(&evs);
    assert!(!ok);
    assert_eq!(msg.as_deref(), Some("Sign-in cancelled."));
    assert!(session.is_finished());
    std::thread::sleep(Duration::from_millis(800));
    assert!(rx.try_iter().all(|e| !matches!(e, LoginEvent::Done { .. })));
}

#[test]
fn drop_inside_callback_does_not_deadlock() {
    use std::sync::{Arc, Mutex};
    let dir = tempfile::tempdir().unwrap();
    let prog = script(&dir, "echo hi\nexit 0");
    let slot: Arc<Mutex<Option<LoginSession>>> = Arc::new(Mutex::new(None));
    let (tx, rx) = mpsc::channel();
    let slot2 = slot.clone();
    let session = start_login_with(&prog, Provider::Claude, SESSION, opts(), move |ev| {
        if matches!(ev, LoginEvent::Done { .. }) {
            // Drop the session right in the callback done.
            drop(slot2.lock().unwrap().take());
            let _ = tx.send(ev);
        }
    })
    .unwrap();
    *slot.lock().unwrap() = Some(session);
    let ev = rx.recv_timeout(Duration::from_secs(5)).expect("deadlock");
    assert!(matches!(ev, LoginEvent::Done { success: true, .. }));
}

#[test]
fn natural_exit_failure_reports_last_line() {
    let (_d, _s, rx) = start(Provider::Claude, "echo 'boom error'\nexit 3", opts());
    let evs = collect_until_done(&rx, Duration::from_secs(10));
    let (ok, msg) = done_of(&evs);
    assert!(!ok);
    assert!(msg.unwrap().contains("boom error"));
}

#[test]
fn natural_exit_success() {
    let (_d, _s, rx) = start(Provider::Claude, "exit 0", opts());
    let evs = collect_until_done(&rx, Duration::from_secs(10));
    assert_eq!(done_of(&evs), (true, None));
}

#[test]
fn timeout_kills_and_reports() {
    let o = LoginOptions {
        timeout: Duration::from_secs(1),
        needs_input_after: Duration::from_secs(60),
        status_poll: None,
    };
    let (_d, _s, rx) = start(Provider::Claude, "sleep 30", o);
    let t = Instant::now();
    let evs = collect_until_done(&rx, Duration::from_secs(4));
    assert!(t.elapsed() < Duration::from_secs(4));
    let (ok, msg) = done_of(&evs);
    assert!(!ok);
    assert!(msg.unwrap().contains("timed out"));
}

#[test]
fn trust_prompt_emits_needs_input() {
    let (_d, session, rx) = start(
        Provider::Antigravity,
        "echo 'Do you trust the files in this folder?'\nsleep 30",
        opts(),
    );
    let start = Instant::now();
    loop {
        let left = Duration::from_secs(5)
            .checked_sub(start.elapsed())
            .expect("expected NeedsInput");
        match rx.recv_timeout(left).expect("expected NeedsInput") {
            LoginEvent::NeedsInput { session, provider } => {
                assert_eq!(session, SESSION);
                assert_eq!(provider, Provider::Antigravity);
                break;
            }
            LoginEvent::Done { .. } => panic!("Done arrived too early"),
            _ => {}
        }
    }
    session.cancel();
}

#[test]
fn silent_cli_emits_needs_input_after_timer() {
    let o = LoginOptions {
        timeout: Duration::from_secs(60),
        needs_input_after: Duration::from_millis(500),
        status_poll: None,
    };
    let (_d, _s, rx) = start(Provider::Antigravity, "sleep 30", o);
    let start = Instant::now();
    loop {
        let left = Duration::from_secs(4)
            .checked_sub(start.elapsed())
            .expect("expected NeedsInput");
        if let LoginEvent::NeedsInput { .. } = rx.recv_timeout(left).expect("expected NeedsInput") {
            break;
        }
    }
}

#[test]
fn reconnect_ignores_startup_logged_in_as() {
    let url = "https://claude.ai/oauth/authorize?client_id=abc&response_type=code&state=s2";
    let body = format!(
        r#"if [ "$1" = auth ] && [ "$2" = login ]; then :; else echo "args sai: $*"; exit 1; fi
echo "Logged in as old@example.com"
printf '\033]8;;{url}\033\\Sign in\033]8;;\033\\\n'
sleep 0.2
echo "Logged in as new@example.com"
sleep 30"#
    );
    let (_d, _s, rx) = start(Provider::Claude, &body, opts());
    let evs = collect_until_done(&rx, Duration::from_secs(10));
    assert!(
        evs.iter()
            .any(|e| matches!(e, LoginEvent::Url { url: u, .. } if u == url)),
        "The startup Logged in as line must leave the session open. Url must precede Done: {evs:?}"
    );
    assert_eq!(done_of(&evs), (true, None));
}

#[test]
fn auth_error_while_running_emits_needs_input_instead_of_killing() {
    let (_d, session, rx) = start(
        Provider::Antigravity,
        "echo 'Authentication failed, enter code again:'\nread code\necho 'Login successful'\nsleep 30",
        opts(),
    );
    let start = Instant::now();
    loop {
        let left = Duration::from_secs(5)
            .checked_sub(start.elapsed())
            .expect("expected NeedsInput");
        match rx.recv_timeout(left).expect("expected NeedsInput") {
            LoginEvent::NeedsInput { .. } => break,
            LoginEvent::Done { .. } => {
                panic!("Keep the CLI alive while it waits for another input")
            }
            _ => {}
        }
    }
    session.send_input("123456\r").unwrap();
    let evs = collect_until_done(&rx, Duration::from_secs(5));
    assert_eq!(done_of(&evs), (true, None));
}

/// When the fake CLI records the login that changes what `auth status` reports.
#[derive(Clone, Copy)]
enum LogsIn {
    /// Before it prints the URL, like a CLI that renews its token on its own.
    AtStartup,
    /// One second after it prints the URL.
    AfterOneSecond,
    /// Only when the test writes the mark file.
    WhenTestSays,
}

/// A fake CLI for status polling. `auth status --json` answers `before` or `after` depending on a
/// mark file, then counts the answer in a probes file. `auth login` prints the OAuth URL and keeps
/// running without reporting success, so only the status poll can finish the session.
fn status_script(dir: &tempfile::TempDir, before: &str, after: &str, logs_in: LogsIn) -> PathBuf {
    let url = "https://claude.ai/oauth/authorize?client_id=abc&response_type=code&state=st";
    let mark = dir.path().join("logged-in");
    let probes = dir.path().join("probes");
    let touch = format!("touch '{}'", mark.display());
    let (early, late) = match logs_in {
        LogsIn::AtStartup => (touch, "sleep 30".to_string()),
        LogsIn::AfterOneSecond => (String::new(), format!("sleep 1\n{touch}\nsleep 30")),
        LogsIn::WhenTestSays => (String::new(), "sleep 30".to_string()),
    };
    let body = format!(
        r#"if [ "$1" = auth ] && [ "$2" = status ]; then
  if [ -f '{mark}' ]; then echo '{after}'; else echo '{before}'; fi
  echo >> '{probes}'
  exit 0
fi
if [ "$1" = auth ] && [ "$2" = login ]; then :; else echo "args sai: $*"; exit 1; fi
{early}
printf '\033]8;;{url}\033\\Sign in\033]8;;\033\\\n'
{late}"#,
        mark = mark.display(),
        probes = probes.display()
    );
    script(dir, &body)
}

fn status_opts() -> LoginOptions {
    LoginOptions {
        status_poll: Some(Duration::from_millis(300)),
        ..opts()
    }
}

fn start_status(
    before: &str,
    after: &str,
    logs_in: LogsIn,
) -> (tempfile::TempDir, LoginSession, Receiver<LoginEvent>) {
    let dir = tempfile::tempdir().unwrap();
    let prog = status_script(&dir, before, after, logs_in);
    let (tx, rx) = mpsc::channel();
    let s = start_login_with(&prog, Provider::Claude, SESSION, status_opts(), move |ev| {
        let _ = tx.send(ev);
    })
    .unwrap();
    (dir, s, rx)
}

/// There is no `Done` in `d`.
fn assert_no_done(rx: &Receiver<LoginEvent>, d: Duration, why: &str) {
    let until = Instant::now() + d;
    while let Some(left) = until.checked_duration_since(Instant::now()) {
        match rx.recv_timeout(left) {
            Ok(LoginEvent::Done { .. }) => panic!("{why}"),
            Ok(_) => {}
            Err(_) => break,
        }
    }
}

/// Waits until `auth status` has answered once more.
fn wait_for_next_probe(dir: &tempfile::TempDir) {
    let probes = dir.path().join("probes");
    let count = || std::fs::read_to_string(&probes).map_or(0, |text| text.lines().count());
    let seen = count();
    let start = Instant::now();
    while count() == seen {
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "No status probe after the URL"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
}

const OLD: &str = r#"{"loggedIn":true,"loginExpiresAt":"2026-12-01T00:00:00Z"}"#;
const NEW: &str = r#"{"loggedIn":true,"loginExpiresAt":"2027-01-01T00:00:00Z"}"#;

#[test]
fn auth_status_poll_detects_new_login() {
    let (_d, _s, rx) = start_status(r#"{"loggedIn":false}"#, NEW, LogsIn::AfterOneSecond);
    let evs = collect_until_done(&rx, Duration::from_secs(10));
    assert_eq!(done_of(&evs), (true, None));
}

#[test]
fn auth_status_poll_detects_reconnect_by_new_expiry() {
    let (dir, _s, rx) = start_status(OLD, NEW, LogsIn::WhenTestSays);
    while !matches!(
        rx.recv_timeout(Duration::from_secs(10))
            .expect("expected Url"),
        LoginEvent::Url { .. }
    ) {}
    // The poll compares with the first answer it gets after the URL. Log in only once it has one,
    // or a slow machine takes the new expiry as that reference and never sees a change.
    wait_for_next_probe(&dir);
    std::fs::write(dir.path().join("logged-in"), "").unwrap();
    let evs = collect_until_done(&rx, Duration::from_secs(10));
    assert_eq!(done_of(&evs), (true, None));
}

#[test]
fn auth_status_unchanged_does_not_finish() {
    let (_d, s, rx) = start_status(NEW, NEW, LogsIn::AfterOneSecond);
    // Wait until the CLI fake "enters" (1 s) and a few cycles of asking for status.
    assert_no_done(
        &rx,
        Duration::from_secs(3),
        "An unchanged status must leave sign-in incomplete",
    );
    s.cancel();
}

#[test]
fn token_refresh_at_startup_is_not_a_new_login() {
    let (_d, s, rx) = start_status(OLD, NEW, LogsIn::AtStartup);
    assert_no_done(
        &rx,
        Duration::from_secs(3),
        "Refreshing a token on startup must leave sign-in incomplete",
    );
    s.cancel();
}

#[test]
fn antigravity_uses_acp_login_emits_url_and_needs_code_then_finishes_on_code_submit() {
    let url = "https://accounts.google.com/o/oauth2/auth?client_id=123&redirect_uri=https%3A%2F%2Fantigravity.google%2Foauth-callback&response_type=code&state=s1";
    let body = format!(
        r#"[ "$1" = "acp" ] && [ "$2" = "--login" ] && [ -n "$SSH_CONNECTION" ] || exit 9
printf '%s\n\n  %s\n\n%s\n' \
  'Open this link in a browser to log in with Google:' \
  '{url}' \
  'Then paste the authorization code, or the full URL of the page you land on, and press Enter:'
IFS= read -r code
code=$(printf '%s' "$code" | tr -d '\r')
[ "$code" = "my-auth-code" ] || exit 8
exit 0"#
    );
    let (_d, session, rx) = start(Provider::Antigravity, &body, opts());
    let start_t = Instant::now();
    let mut got_url = false;
    let mut got_code = false;
    while !(got_url && got_code) {
        let left = Duration::from_secs(5)
            .checked_sub(start_t.elapsed())
            .expect("expected Url or NeedsCode");
        match rx.recv_timeout(left).expect("expected Url or NeedsCode") {
            LoginEvent::Url { url: u, .. } if u == url => got_url = true,
            LoginEvent::NeedsCode {
                provider, optional, ..
            } => {
                assert_eq!(provider, Provider::Antigravity);
                assert!(!optional, "agy requires pasting a code");
                got_code = true;
            }
            LoginEvent::NeedsInput { .. } => {
                panic!("Antigravity acp --login must not emit NeedsInput");
            }
            LoginEvent::Done { .. } => panic!("Done arrived before code entry"),
            _ => {}
        }
    }

    session.send_input("my-auth-code\r").unwrap();
    let evs = collect_until_done(&rx, Duration::from_secs(5));
    assert!(
        evs.iter()
            .all(|e| !matches!(e, LoginEvent::NeedsInput { .. })),
        "NeedsInput must not be emitted after sending the code: {evs:?}"
    );
    assert_eq!(done_of(&evs), (true, None));
}

#[test]
fn antigravity_bad_code_reports_cli_error() {
    let url = "https://accounts.google.com/o/oauth2/auth?client_id=123&redirect_uri=https%3A%2F%2Fantigravity.google%2Foauth-callback&response_type=code&state=s2";
    let body = format!(
        r#"printf '%s\n\n  %s\n\n%s\n' \
  'Open this link in a browser to log in with Google:' \
  '{url}' \
  'Then paste the authorization code, or the full URL of the page you land on, and press Enter:'
IFS= read -r code
printf "\ncouldn't log in: token exchange failed: oauth2: \"invalid_grant\" \"Malformed auth code.\"\n"
exit 1"#
    );
    let (_d, session, rx) = start(Provider::Antigravity, &body, opts());
    let start_t = Instant::now();
    loop {
        let left = Duration::from_secs(5)
            .checked_sub(start_t.elapsed())
            .expect("expected NeedsCode");
        match rx.recv_timeout(left).expect("expected NeedsCode") {
            LoginEvent::NeedsCode { .. } => break,
            LoginEvent::Done { .. } => panic!("Done arrived before code entry"),
            _ => {}
        }
    }
    session.send_input("bad-code\r").unwrap();
    let evs = collect_until_done(&rx, Duration::from_secs(5));
    let (ok, msg) = done_of(&evs);
    assert!(!ok);
    assert!(
        msg.as_deref().is_some_and(|m| m.contains("invalid_grant")),
        "Expected invalid_grant in the error: {msg:?}"
    );
}

#[test]
fn codex_uses_login_subcommand_emits_url_and_finishes() {
    let url = "https://auth.openai.com/oauth/authorize?client_id=abc&response_type=code&state=s3";
    let body = format!(
        r#"[ "$1" = "login" ] || exit 9
sleep 1
printf '{url}\n'
sleep 0.2
echo "Successfully logged in"
exit 0"#
    );
    let opts = LoginOptions {
        needs_input_after: Duration::from_millis(100),
        ..opts()
    };
    let (_d, _s, rx) = start(Provider::Codex, &body, opts);
    let evs = collect_until_done(&rx, Duration::from_secs(5));
    assert!(
        evs.iter()
            .any(|e| matches!(e, LoginEvent::Url { url: u, .. } if u == url)),
        "Missing Url: {evs:?}"
    );
    assert!(
        evs.iter().all(|e| !matches!(
            e,
            LoginEvent::NeedsCode { .. } | LoginEvent::NeedsInput { .. }
        )),
        "Codex must not emit NeedsCode or NeedsInput: {evs:?}"
    );
    assert_eq!(done_of(&evs), (true, None));
}

#[test]
fn antigravity_reprompt_after_bad_code_emits_needs_code_again() {
    let url = "https://accounts.google.com/o/oauth2/auth?client_id=123&redirect_uri=https%3A%2F%2Fantigravity.google%2Foauth-callback&response_type=code&state=s4";
    let body = format!(
        r#"prompt() {{
  printf '%s\n\n  %s\n\n%s\n' \
    'Open this link in a browser to log in with Google:' \
    '{url}' \
    'Then paste the authorization code, or the full URL of the page you land on, and press Enter:'
}}
prompt
IFS= read -r code
code=$(printf '%s' "$code" | tr -d '\r')
[ "$code" = "good-code" ] && exit 0
echo "Invalid code, try again."
prompt
IFS= read -r code
code=$(printf '%s' "$code" | tr -d '\r')
[ "$code" = "good-code" ] || exit 8
exit 0"#
    );
    let (_d, session, rx) = start(Provider::Antigravity, &body, opts());

    let wait_needs_code = |what: &str| loop {
        match rx
            .recv_timeout(Duration::from_secs(5))
            .unwrap_or_else(|_| panic!("{what}"))
        {
            LoginEvent::NeedsCode { optional, .. } => {
                assert!(!optional);
                break;
            }
            LoginEvent::NeedsInput { .. } => panic!("Unexpected NeedsInput"),
            LoginEvent::Done { .. } => panic!("Done arrived too early: {what}"),
            _ => {}
        }
    };
    wait_needs_code("missing initial NeedsCode");
    session.send_input("bad-code\r").unwrap();
    wait_needs_code("missing NeedsCode after the CLI asked again");
    session.send_input("good-code\r").unwrap();
    let evs = collect_until_done(&rx, Duration::from_secs(5));
    assert_eq!(done_of(&evs), (true, None));
}

#[test]
fn login_cli_receives_the_wide_terminal_and_session_id() {
    let (_dir, session, rx) = start(
        Provider::Codex,
        r#"test "$TERM" = xterm-256color && test "$(stty size)" = "30 512" || exit 3
echo "Successfully logged in""#,
        opts(),
    );
    assert_eq!(session.id(), SESSION);
    let events = collect_until_done(&rx, Duration::from_secs(10));
    assert!(done_of(&events).0, "{events:?}");
}
