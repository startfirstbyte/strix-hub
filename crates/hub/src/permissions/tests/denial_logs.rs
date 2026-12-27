use super::*;
use std::time::Duration;

const PRIVATE: &str = "private-208";
pub(crate) struct Capture {
    file: tempfile::NamedTempFile,
    _guard: tracing::subscriber::DefaultGuard,
}

impl Capture {
    pub(crate) fn start() -> Self {
        crate::keep_debug_callsites_enabled();
        let file = tempfile::NamedTempFile::new().unwrap();
        let subscriber = tracing_subscriber::fmt()
            .with_ansi(false)
            .with_max_level(tracing::Level::DEBUG)
            .with_writer(file.reopen().unwrap())
            .finish();
        Self {
            file,
            _guard: tracing::subscriber::set_default(subscriber),
        }
    }

    pub(crate) fn text(&self) -> String {
        std::fs::read_to_string(self.file.path()).unwrap()
    }

    pub(crate) fn check(
        &self,
        source: &str,
        tool: &str,
        ids: Option<(i64, i64)>,
        request: Option<i64>,
        task: Option<i64>,
    ) {
        let log = std::fs::read_to_string(self.file.path()).unwrap();
        let events: Vec<_> = log
            .lines()
            .filter(|line| line.contains("Permission denied"))
            .collect();
        assert_eq!(events.len(), 1, "{log}");
        let line = events[0];
        for expected in [
            "INFO",
            "strix::permissions",
            &format!("source=\"{source}\""),
            &format!("tool=\"{tool}\""),
        ] {
            assert!(line.contains(expected), "{line}");
        }
        for (field, value) in [
            ("member", ids.map(|v| v.0)),
            ("room", ids.map(|v| v.1)),
            ("task", task),
            ("request", request),
        ] {
            let actual = line
                .split_whitespace()
                .find_map(|s| s.strip_prefix(&format!("{field}=")));
            assert_eq!(actual, value.map(|v| v.to_string()).as_deref(), "{line}");
        }
        for secret in [
            PRIVATE,
            "User denied permission",
            "The approval",
            "The action cannot",
            "could not identify",
            "Missing tool_name",
            "hub_status",
            "only edit",
        ] {
            assert!(!line.contains(secret), "{line}");
        }
    }
}

#[test]
fn user_denial_uses_the_cards_task_and_redacts_command_and_note() {
    let (h, code, member, _) = setup();
    let room = rid_of(&h, &code);
    let id = h
        .add_permission_requests(member, &[bash("echo private-208 /private-208")])
        .unwrap()[0];
    {
        let c = h.conn();
        c.execute("INSERT INTO plans(id,room_id) VALUES(208,?1)", [room])
            .unwrap();
        c.execute("INSERT INTO tasks(id,plan_id,member_id,label_id,title) VALUES(208,208,?1,(SELECT min(id) FROM labels),'private-208')",[member]).unwrap();
        c.execute(
            "UPDATE permission_requests SET task_id=208 WHERE id=?1",
            [id],
        )
        .unwrap();
    }
    let capture = Capture::start();
    h.decide_permission(id, "deny", None, Some("private-208 note"))
        .unwrap();
    assert!(h.decide_permission(id, "deny", None, None).is_err());
    capture.check("user", "Bash", Some((member, room)), Some(id), Some(208));
}

#[test]
fn expired_sweep_logs_once_and_sanitizes_stored_tool() {
    let (h, code, member, _) = setup();
    let id = h
        .add_permission_requests(member, &[bash("echo private-208")])
        .unwrap()[0];
    h.conn()
        .execute(
            "UPDATE permission_requests SET created_at=0,tool_name='/private-208' WHERE id=?1",
            [id],
        )
        .unwrap();
    let capture = Capture::start();
    h.permission_requests(&code).unwrap();
    h.permission_requests(&code).unwrap();
    capture.check(
        "expired",
        "unknown",
        Some((member, rid_of(&h, &code))),
        Some(id),
        None,
    );
}

#[tokio::test]
async fn write_policy_hides_path_without_creating_card() {
    let (h, code, writer, member) = setup();
    let h = std::sync::Arc::new(h);
    h.set_test_writer(&code, Some(writer)).unwrap();
    let capture = Capture::start();
    let result = h
        .claude_permission(
            Some(&key_of(&h, member)),
            "Edit",
            &json!({"file_path":"C:/code/perm/private-208"}),
        )
        .await;
    assert!(matches!(result, PromptOutcome::Deny(_)));
    assert!(h.permission_requests(&code).unwrap().is_empty());
    capture.check(
        "write_policy",
        "Edit",
        Some((member, rid_of(&h, &code))),
        None,
        None,
    );
}

#[tokio::test]
async fn not_reviewable_does_not_echo_provider_reason() {
    let (h, code, member, _) = setup();
    let h = std::sync::Arc::new(h);
    let capture = Capture::start();
    assert!(
        !h.ask_provider_approval(member, "Bash", " ", Some(PRIVATE))
            .await
            .unwrap()
    );
    capture.check(
        "not_reviewable",
        "Bash",
        Some((member, rid_of(&h, &code))),
        None,
        None,
    );
}

#[tokio::test]
async fn turn_ended_has_no_card() {
    let (h, code, member, _) = setup();
    let h = std::sync::Arc::new(h);
    let capture = Capture::start();
    assert!(
        !h.ask_provider_approval(member, "Edit", "Write /private-208", Some(PRIVATE))
            .await
            .unwrap()
    );
    capture.check(
        "turn_ended",
        "Edit",
        Some((member, rid_of(&h, &code))),
        None,
        None,
    );
}

#[tokio::test]
async fn unidentified_does_not_echo_an_arbitrary_tool() {
    let h = std::sync::Arc::new(hub());
    let capture = Capture::start();
    let result = h
        .claude_permission(None, PRIVATE, &json!({"command":PRIVATE}))
        .await;
    assert!(matches!(result, PromptOutcome::Deny(_)));
    capture.check("unidentified", "unknown", None, None, None);
}

#[tokio::test]
async fn error_keeps_known_ids_without_echoing_the_error() {
    let (h, code, member, _) = setup();
    let h = std::sync::Arc::new(h);
    h.set_room_permission_mode(&code, RoomPermissionMode::Auto)
        .unwrap();
    begin_user_turn(&h, member);
    let capture = Capture::start();
    let result = h
        .claude_permission(Some(&key_of(&h, member)), "", &json!({"command":PRIVATE}))
        .await;
    assert!(matches!(result, PromptOutcome::Deny(_)));
    h.add_turn_denials(
        member,
        &[Denial {
            tool_name: String::new(),
            input: json!({"command": PRIVATE}),
        }],
        0,
    )
    .unwrap();
    capture.check(
        "error",
        "unknown",
        Some((member, rid_of(&h, &code))),
        None,
        None,
    );
}

#[tokio::test]
async fn live_timeout_and_provider_cleanup_log_once() {
    let (h, code, member, _) = setup();
    let h = std::sync::Arc::new(h);
    h.set_test_writer(&code, Some(member)).unwrap();
    h.set_room_permission_mode(&code, RoomPermissionMode::Auto)
        .unwrap();
    begin_user_turn(&h, member);
    let capture = Capture::start();
    let result = h
        .ask_permission_in_turn(
            &key_of(&h, member),
            "Bash",
            &json!({"command":PRIVATE}),
            Duration::ZERO,
        )
        .await
        .unwrap();
    assert!(matches!(result, PromptOutcome::Deny(_)));
    h.expire_provider_approvals(Some(member)).unwrap();
    h.add_turn_denials(member, &[bash(PRIVATE)], 0).unwrap();
    let card = &h.permission_requests(&code).unwrap()[0];
    assert_eq!(card.status, "expired");
    capture.check(
        "expired",
        "Bash",
        Some((member, rid_of(&h, &code))),
        Some(card.id),
        None,
    );
}

#[tokio::test]
async fn timeout_with_a_retryable_card_logs_without_closing_it() {
    let (h, code, member, _) = setup();
    let h = std::sync::Arc::new(h);
    let capture = Capture::start();
    let outcome = h
        .ask_permission_in_turn(
            &key_of(&h, member),
            "Bash",
            &json!({"command":"npm test private-208"}),
            Duration::ZERO,
        )
        .await
        .unwrap();
    assert!(matches!(outcome, PromptOutcome::Deny(_)));
    let card = &h.permission_requests(&code).unwrap()[0];
    assert_eq!(card.status, "pending");
    capture.check(
        "expired",
        "Bash",
        Some((member, rid_of(&h, &code))),
        Some(card.id),
        None,
    );
}

#[test]
fn final_only_provider_denial_does_not_create_a_card() {
    let (h, code, member, _) = setup();
    h.set_test_writer(&code, Some(member)).unwrap();
    h.set_room_permission_mode(&code, RoomPermissionMode::Auto)
        .unwrap();
    begin_user_turn(&h, member);
    let capture = Capture::start();
    assert!(
        h.add_turn_denials(member, &[bash(PRIVATE)], 0)
            .unwrap()
            .is_empty()
    );
    assert!(h.permission_requests(&code).unwrap().is_empty());
    capture.check(
        "provider_exit",
        "Bash",
        Some((member, rid_of(&h, &code))),
        None,
        None,
    );
}

#[test]
fn user_denial_of_live_provider_card_is_not_repeated_on_cleanup() {
    for provider in [
        crate::agents::Provider::Codex,
        crate::agents::Provider::Antigravity,
    ] {
        let (h, code, _, _) = setup();
        let member = h
            .launch_test_agent(&code, provider, &["Code review"])
            .unwrap();
        let room = rid_of(&h, &code);
        let (id, rx) = {
            let conn = h.conn();
            conn.execute("INSERT INTO permission_requests(room_id,member_id,provider,tool_name,input_json,command)
                VALUES(?1,?2,?3,'Edit','{\"provider_approval\":true}','Write /private-208')",
                params![room,member,provider.app()]).unwrap();
            let id = conn.last_insert_rowid();
            (id, h.prompt_waits.subscribe(id, member))
        };
        let capture = Capture::start();
        h.decide_permission(id, "deny", None, Some(PRIVATE))
            .unwrap();
        assert!(matches!(*rx.borrow(), Some(PromptOutcome::Deny(_))));
        h.expire_provider_approvals(Some(member)).unwrap();
        capture.check("user", "Edit", Some((member, room)), Some(id), None);
    }
}

#[tokio::test]
async fn auto_non_writer_bash_and_final_echo_log_once() {
    let (h, code, writer, member) = setup();
    let h = std::sync::Arc::new(h);
    h.set_test_writer(&code, Some(writer)).unwrap();
    h.set_room_permission_mode(&code, RoomPermissionMode::Auto)
        .unwrap();
    h.begin_task_turn(member, &h.turn_start(member).unwrap())
        .unwrap();
    let denial = bash(PRIVATE);
    let capture = Capture::start();
    let result = h
        .claude_permission(Some(&key_of(&h, member)), "Bash", &denial.input)
        .await;
    assert!(matches!(result, PromptOutcome::Deny(_)));
    assert!(!h.active_turns.lock().unwrap()[&member].claude_denied);
    h.add_turn_denials(member, &[denial], 0).unwrap();
    assert!(h.active_turns.lock().unwrap()[&member].claude_denied);
    capture.check(
        "write_policy",
        "Bash",
        Some((member, rid_of(&h, &code))),
        None,
        None,
    );
}
