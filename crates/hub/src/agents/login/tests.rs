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
    // The curse of holding back, not U+FFFD.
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

    let agy_out = "Visit https://accounts.google.com/o/oauth2/v2/auth?client_id=123 to sign in.";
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
        detect("Then paste the authorization code, or the full URL of the page, and press Enter:"),
        Some(false)
    );
    assert_eq!(detect("paste code here:"), Some(false));
    assert_eq!(detect("waiting for browser..."), None);
    // The ConPTY sticky output is still recognizable.
    assert_eq!(detect("Pastecodehereifprompted>"), Some(true));
}

#[test]
fn cursor_forward_becomes_spaces() {
    assert_eq!(
        strip_ansi("Do\x1b[1Cyou\x1b[Ctrust\x1b[3Cit"),
        "Do you trust   it"
    );
    // Searching for odd numbers (not numbers) does not produce traces.
    assert_eq!(strip_ansi("a\x1b[?1Cb"), "ab");
    // Limit the number of markings.
    assert_eq!(strip_ansi("\x1b[99999C").len(), 256);
}

#[test]
fn input_prompt_markers_match_glued_conpty_output() {
    // This is the Claude TUI trusted voice box.
    let glued = squash(
        "Accessingworkspace:C:\\Users\\userQuicksafetycheck:Isthisaprojectyoucreated\
             oroneyoutrust?❯No,exitYes,Itrustthisfolderentertoconfirm·esctocancel",
    );
    assert!(
        INPUT_PROMPT_MARKERS
            .iter()
            .any(|m| contains_loose(&glued, m))
    );
    assert!(contains_loose(
        &squash("PressEnterto continue"),
        "press enter to continue"
    ));
    assert!(
        !INPUT_PROMPT_MARKERS
            .iter()
            .any(|m| contains_loose(&squash("Opening browser to sign in…"), m))
    );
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

#[derive(Debug)]
struct MockKiller {
    killed: Arc<AtomicBool>,
}

impl ChildKiller for MockKiller {
    fn kill(&mut self) -> std::io::Result<()> {
        self.killed.store(true, Ordering::SeqCst);
        Ok(())
    }

    fn clone_killer(&self) -> Box<dyn ChildKiller + Send + Sync> {
        Box::new(Self {
            killed: Arc::clone(&self.killed),
        })
    }
}

struct MockWriter {
    dropped: Arc<AtomicBool>,
}

impl Write for MockWriter {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Drop for MockWriter {
    fn drop(&mut self) {
        self.dropped.store(true, Ordering::SeqCst);
    }
}

#[test]
fn poisoned_login_mutexes_still_kill_child_and_release_pty() {
    let killed = Arc::new(AtomicBool::new(false));
    let writer_dropped = Arc::new(AtomicBool::new(false));
    let pair = native_pty_system()
        .openpty(PtySize::default())
        .expect("open test pty");

    let shared = Arc::new(Shared {
        provider: Provider::Claude,
        spec: &CLAUDE_SPEC,
        session: 42,
        on_event: Arc::new(|_| {}),
        done: AtomicBool::new(false),
        cancelled: AtomicBool::new(false),
        user_interacted: AtomicBool::new(false),
        url_seen: AtomicBool::new(false),
        needs_code_sent: AtomicBool::new(false),
        needs_input_sent: AtomicBool::new(false),
        tail: Mutex::new("initial".into()),
        since_input: Mutex::new("prompt".into()),
        outcome_tail: Mutex::new("banner".into()),
        killer: Mutex::new(Some(Box::new(MockKiller {
            killed: Arc::clone(&killed),
        }))),
        master: Mutex::new(Some(pair.master)),
        writer: Mutex::new(Some(Box::new(MockWriter {
            dropped: Arc::clone(&writer_dropped),
        }))),
    });

    let poison_all = Arc::clone(&shared);
    let handle = std::thread::spawn(move || {
        let _k = poison_all.killer.lock().unwrap();
        let _w = poison_all.writer.lock().unwrap();
        let _m = poison_all.master.lock().unwrap();
        let _t = poison_all.tail.lock().unwrap();
        let _s = poison_all.since_input.lock().unwrap();
        let _o = poison_all.outcome_tail.lock().unwrap();
        panic!("poison all login session mutexes");
    });
    assert!(handle.join().is_err());
    assert!(shared.killer.is_poisoned());
    assert!(shared.writer.is_poisoned());
    assert!(shared.master.is_poisoned());
    assert!(shared.tail.is_poisoned());
    assert!(shared.since_input.is_poisoned());
    assert!(shared.outcome_tail.is_poisoned());

    shared.kill_child();
    assert!(killed.load(Ordering::SeqCst));
    assert!(!shared.killer.is_poisoned());
    assert!(lock_or_recover(&shared.killer, "login_killer").is_none());

    shared.drop_master();
    assert!(writer_dropped.load(Ordering::SeqCst));
    assert!(!shared.writer.is_poisoned());
    assert!(!shared.master.is_poisoned());
    assert!(lock_or_recover(&shared.writer, "login_writer").is_none());
    assert!(lock_or_recover(&shared.master, "login_master").is_none());

    assert_eq!(shared.tail_snapshot(), "initial");
    assert_eq!(
        append_capped(&shared.tail, "login_tail", " + next"),
        "initial + next"
    );
    assert!(!shared.tail.is_poisoned());

    let session = LoginSession {
        id: 42,
        shared: Arc::clone(&shared),
    };
    let err = session
        .send_input("code\n")
        .expect_err("writer was already released");
    assert!(err.to_string().contains("closed"));
    assert!(!shared.since_input.is_poisoned());
    assert!(!shared.outcome_tail.is_poisoned());
    assert!(lock_or_recover(&shared.since_input, "login_since_input").is_empty());
    assert!(lock_or_recover(&shared.outcome_tail, "login_outcome_tail").is_empty());
}
