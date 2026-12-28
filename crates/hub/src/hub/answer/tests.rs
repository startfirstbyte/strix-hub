use super::*;
use crate::agents::{AnswerJob, RunningTurns, admit_agent_turn};
use crate::hub::RoomInfo;
use crate::memguard::{MemoryGuard, MemoryStatus};

struct Fixture {
    hub: Arc<Hub>,
    room: RoomInfo,
    member: i64,
    _dir: tempfile::TempDir,
}

fn fixture() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let hub = Arc::new(Hub::new(crate::db::open_in_memory().unwrap()));
    let room = hub
        .create_room("", "Work", dir.path().to_str(), "review")
        .unwrap();
    let member = hub
        .launch_test_agent(&room.code, Provider::Claude, &["Planning"])
        .unwrap();
    Fixture {
        hub,
        room,
        member,
        _dir: dir,
    }
}

impl Fixture {
    fn column<T: rusqlite::types::FromSql>(&self, sql: &str, id: i64) -> T {
        self.hub.conn().query_row(sql, [id], |r| r.get(0)).unwrap()
    }

    fn key(&self, member: i64) -> String {
        self.column("SELECT session_key FROM members WHERE id = ?1", member)
    }

    /// Queue a user message for the member, as if another agent held the writer lock.
    fn ask_blocked(&self, member: i64, body: &str) -> i64 {
        let label: String = self.column("SELECT label FROM members WHERE id = ?1", member);
        let message = self
            .hub
            .post_user(&self.room.code, &format!("@{label} {body}"))
            .unwrap();
        crate::lock_or_recover(&self.hub.queued_notice, "queued_notice").insert(member);
        message
    }

    fn begin(&self, member: i64, message: i64) -> Result<AnswerJob> {
        self.hub.begin_answer_run(member, message)
    }

    fn queued(&self) -> Vec<i64> {
        self.hub
            .queued_requests(&self.room.code)
            .unwrap()
            .iter()
            .map(|q| q.message_id)
            .collect()
    }

    /// The bodies of the answer run replies to `message`.
    fn answers(&self, message: i64) -> Vec<String> {
        self.hub
            .conn()
            .prepare(
                "SELECT body FROM messages WHERE reply_to_id = ?1 AND from_answer_run = 1 ORDER BY id",
            )
            .unwrap()
            .query_map([message], |r| r.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap()
    }

    fn events(&self, part: &str) -> usize {
        self.hub
            .messages(&self.room.code, 0)
            .unwrap()
            .iter()
            .filter(|m| m.kind == MessageKind::Event && m.body.contains(part))
            .count()
    }

    fn admit(&self, member: i64) -> TurnStart {
        admit_agent_turn(
            &self.hub,
            &mut RunningTurns::new(),
            member,
            &CancellationToken::new(),
        )
        .unwrap()
        .expect("turn admitted")
        .1
    }
}

#[test]
fn a_blocked_question_is_answered() {
    let f = fixture();
    let question = f.ask_blocked(f.member, "what does this task do?");
    let job = f.begin(f.member, question).unwrap();

    f.hub
        .commit_answer_run(&job, "It plans the work.\nSTRIX_ANSWERED\n")
        .unwrap();

    assert_eq!(f.answers(question), ["It plans the work."]);
    assert!(f.queued().is_empty());
    assert!(f.hub.agents_with_work_after(0).unwrap().is_empty());
}

#[test]
fn an_action_request_stays_queued() {
    let f = fixture();
    let request = f.ask_blocked(f.member, "fix the upload bug");
    let job = f.begin(f.member, request).unwrap();

    f.hub
        .commit_answer_run(&job, "I will fix it when the current work ends.")
        .unwrap();

    assert_eq!(f.answers(request).len(), 1);
    assert_eq!(f.queued(), [request]);
    assert_eq!(f.hub.agents_with_work_after(0).unwrap(), [f.member]);
}

#[test]
fn answered_without_a_reply_keeps_the_request() {
    let f = fixture();
    let question = f.ask_blocked(f.member, "why?");
    let job = f.begin(f.member, question).unwrap();

    f.hub.commit_answer_run(&job, "  STRIX_ANSWERED  ").unwrap();

    assert!(f.answers(question).is_empty());
    assert_eq!(f.queued(), [question]);
    assert_eq!(f.events("could not answer"), 1);
}

#[test]
fn only_a_whole_last_line_is_the_marker() {
    assert_eq!(split_marker("Yes.\r\nSTRIX_ANSWERED"), ("Yes.", true));
    for reply in [
        "Say STRIX_ANSWERED",
        "STRIX_ANSWERED\nbut not yet",
        "Yes.\n  STRIX_ANSWERED",
    ] {
        assert_eq!(split_marker(reply), (reply, false));
    }
}

#[test]
fn an_answer_context_has_no_key() {
    let f = fixture();
    f.hub
        .post_user(&f.room.code, "earlier note about uploads")
        .unwrap();
    let question = f.ask_blocked(f.member, "which upload?");

    let job = f.begin(f.member, question).unwrap();

    assert!(!job.prompt.contains(&f.key(f.member)), "{}", job.prompt);
    assert!(!job.prompt.contains("member_key"), "{}", job.prompt);
    assert!(
        job.prompt.contains("earlier note about uploads"),
        "{}",
        job.prompt
    );
    assert!(
        job.prompt.contains("## Message to answer"),
        "{}",
        job.prompt
    );
    assert_eq!(
        job.prompt.matches("which upload?").count(),
        1,
        "{}",
        job.prompt
    );
    // Building the context reads nothing on the member's behalf.
    let read: Option<i64> = f.column(
        "SELECT read_upto_msg_id FROM members WHERE id = ?1",
        f.member,
    );
    assert_eq!(read, None);
}

#[test]
fn answer_runs_are_limited() {
    let f = fixture();
    let first = f.ask_blocked(f.member, "one?");
    let running = f.begin(f.member, first).unwrap();
    let error = f.begin(f.member, first).err().unwrap().to_string();
    assert!(error.contains("already answering"), "{error}");

    let mut others = vec![running];
    for n in 0..3 {
        // A room takes one member per provider, so the other runs come from other rooms.
        let room = f
            .hub
            .create_room("", "Other", f._dir.path().to_str(), "review")
            .unwrap();
        let member = f
            .hub
            .launch_test_agent(&room.code, Provider::Claude, &["Planning"])
            .unwrap();
        let message = f.hub.post_user(&room.code, "and you?").unwrap();
        crate::lock_or_recover(&f.hub.queued_notice, "queued_notice").insert(member);
        match f.begin(member, message) {
            Ok(job) => others.push(job),
            Err(error) => {
                assert_eq!(n, 2, "{error}");
                assert!(error.to_string().contains("already running"), "{error}");
            }
        }
    }
    assert_eq!(others.len(), 3);

    // A finished run frees its slot.
    others.remove(0);
    drop(f.begin(f.member, first).unwrap());
}

#[test]
fn send_now_is_offered_only_when_safe() {
    let f = fixture();
    let refused = |message| f.begin(f.member, message).err().unwrap().to_string();

    // Waiting for its turn, not for a lock or for itself.
    let question = f.hub.post_user(&f.room.code, "ready?").unwrap();
    assert!(refused(question).contains("busy or waiting"));

    crate::lock_or_recover(&f.hub.queued_notice, "queued_notice").insert(f.member);
    let sql = |text: &str| f.hub.conn().execute(text, [f.member]).unwrap();
    sql("UPDATE members SET quota_until = unixepoch() + 600 WHERE id = ?1");
    assert!(refused(question).contains("busy or waiting"));
    sql("UPDATE members SET quota_until = NULL, app = 'antigravity' WHERE id = ?1");
    let servers = f._dir.path().join(".agents");
    std::fs::create_dir_all(&servers).unwrap();
    std::fs::write(servers.join("mcp_config.json"), "{}").unwrap();
    assert!(refused(question).contains("starts programs of its own"));
    assert!(!f.hub.queued_requests(&f.room.code).unwrap()[0].send_now);
    std::fs::remove_file(servers.join("mcp_config.json")).unwrap();
    assert!(f.hub.queued_requests(&f.room.code).unwrap()[0].send_now);
    sql("UPDATE members SET app = 'claude_code' WHERE id = ?1");

    for wait in [i64::MAX, i64::MAX - 1] {
        crate::lock_or_recover(&f.hub.retry_until, "retry_until").insert(f.member, wait);
        assert!(refused(question).contains("busy or waiting"), "{wait}");
    }
    crate::lock_or_recover(&f.hub.retry_until, "retry_until").clear();

    let label: i64 = f.column(
        "SELECT label_id FROM member_labels WHERE member_id = ?1",
        f.member,
    );
    f.hub
        .conn()
        .execute("INSERT INTO plans(room_id) VALUES (?1)", [f.room.id])
        .unwrap();
    f.hub
        .conn()
        .execute(
            "INSERT INTO tasks(plan_id, member_id, label_id, title, status, waiting_on)
             VALUES ((SELECT max(id) FROM plans), ?1, ?2, 'Pick a colour', 'running', 'user')",
            [f.member, label],
        )
        .unwrap();
    assert!(refused(question).contains("waiting for your answer"));

    assert!(refused(question + 100).contains("no longer queued"));
}

#[test]
fn a_taken_message_is_not_delivered_again() {
    let f = fixture();
    let question = f.ask_blocked(f.member, "what now?");
    let job = f.begin(f.member, question).unwrap();
    f.hub
        .conn()
        .execute(
            "UPDATE inbox SET delivered_at = 1 WHERE member_id = ?1",
            [f.member],
        )
        .unwrap();

    f.hub
        .commit_answer_run(&job, "This.\nSTRIX_ANSWERED")
        .unwrap();

    assert_eq!(f.answers(question), ["This."]);
    let delivered: i64 = f.column(
        "SELECT delivered_at FROM inbox WHERE member_id = ?1",
        f.member,
    );
    assert_eq!(delivered, 1);
}

#[test]
fn a_run_leaves_the_running_turn_alone() {
    let f = fixture();
    f.hub.post_user(&f.room.code, "start the work").unwrap();
    let turn = f.admit(f.member);
    f.hub.read(&f.key(f.member)).unwrap();
    f.hub
        .conn()
        .execute(
            "UPDATE members SET status = 'working', cli_session_id = 'session-of-the-turn'
             WHERE id = ?1",
            [f.member],
        )
        .unwrap();
    let question = f.hub.post_user(&f.room.code, "are you on it?").unwrap();

    let job = f.begin(f.member, question).unwrap();
    f.hub
        .commit_answer_run(&job, "Yes.\nSTRIX_ANSWERED")
        .unwrap();
    drop(job);

    let (status, session): (String, String) = f
        .hub
        .conn()
        .query_row(
            "SELECT status, cli_session_id FROM members WHERE id = ?1",
            [f.member],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(
        (status.as_str(), session.as_str()),
        ("working", "session-of-the-turn")
    );
    let active = crate::lock_or_recover(&f.hub.active_turns, "active_turns");
    assert_eq!(active.get(&f.member).unwrap().inbox_mark, turn.inbox_mark);
}

/// A post outside a Hub turn reads the wakes since the member's last message.
#[test]
fn a_run_reply_does_not_hide_the_users_call_from_a_later_post() {
    let f = fixture();
    let other = f
        .hub
        .launch_test_agent(&f.room.code, Provider::Codex, &["Code"])
        .unwrap();
    let request = f.ask_blocked(f.member, "fix it");
    let job = f.begin(f.member, request).unwrap();
    f.hub.commit_answer_run(&job, "Later.").unwrap();
    let label: i64 = f.column(
        "SELECT label_id FROM member_labels WHERE member_id = ?1",
        f.member,
    );
    let conn = f.hub.conn();
    conn.execute("INSERT INTO plans(room_id) VALUES (?1)", [f.room.id])
        .unwrap();
    conn.execute(
        "INSERT INTO tasks(plan_id, member_id, label_id, title, status)
         VALUES ((SELECT max(id) FROM plans), ?1, ?2, 'Fix', 'running')",
        [f.member, label],
    )
    .unwrap();
    conn.execute("UPDATE plans SET message_id = ?1", [request])
        .unwrap();
    let other = member_by_id(&conn, other).unwrap();
    let call = insert_message(
        &conn,
        f.room.id,
        Some(&other),
        MessageKind::Chat,
        "ping",
        None,
        None,
    )
    .unwrap();
    deliver(&conn, f.room.id, Some(other.id), call, |m| m.id == f.member).unwrap();

    let member = member_by_id(&conn, f.member).unwrap();
    let (posted, _) = f
        .hub
        .post_member_message(&conn, &member, "note", None)
        .unwrap();

    // The user is still waiting, so the message is for them, not for the task.
    let task: Option<i64> = conn
        .query_row(
            "SELECT task_id FROM messages WHERE id = ?1",
            [posted],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(task, None);
}

#[test]
fn a_run_reply_does_not_hide_a_plan_from_a_later_post() {
    let f = fixture();
    let request = f.ask_blocked(f.member, "plan it");
    let job = f.begin(f.member, request).unwrap();
    f.hub.commit_answer_run(&job, "Soon.").unwrap();
    let conn = f.hub.conn();
    conn.execute("INSERT INTO plans(room_id) VALUES (?1)", [f.room.id])
        .unwrap();
    // The run replies a while after the plan was made.
    conn.execute(
        "UPDATE messages SET created_at = created_at + 60 WHERE from_answer_run = 1",
        [],
    )
    .unwrap();

    let member = member_by_id(&conn, f.member).unwrap();
    let (posted, _) = f
        .hub
        .post_member_message(&conn, &member, "PLAN: two tasks", None)
        .unwrap();

    let linked: Option<i64> = conn
        .query_row(
            "SELECT message_id FROM plans WHERE room_id = ?1",
            [f.room.id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(linked, Some(posted));
}

#[test]
fn the_run_reply_is_not_the_turns_reply() {
    let f = fixture();
    let request = f.ask_blocked(f.member, "fix it");
    let job = f.begin(f.member, request).unwrap();
    f.hub.commit_answer_run(&job, "On it.").unwrap();
    drop(job);

    // The turn that reads the request and says nothing is still reported.
    let turn = f.admit(f.member);
    f.hub.read(&f.key(f.member)).unwrap();
    crate::agents::report_unanswered_requests(
        &f.hub.conn(),
        Some(f.member),
        " finished without a reply.",
    )
    .unwrap();
    assert_eq!(f.events("finished without a reply"), 1);

    // The same words from the turn are its own message, not the run's again.
    let posted = f.hub.post_turn_reply(f.member, &turn, "On it.").unwrap();
    let own: i64 = f.column(
        "SELECT count(*) FROM messages WHERE member_id = ?1 AND from_answer_run = 0 AND body = 'On it.'",
        f.member,
    );
    assert_eq!(own, 1, "{posted:?}");
}

#[test]
fn a_run_reply_does_not_count_toward_the_hourly_limit() {
    let f = fixture();
    f.hub
        .conn()
        .execute("UPDATE rooms SET turn_limit_per_hour = 1", [])
        .unwrap();
    let question = f.ask_blocked(f.member, "there?");
    let job = f.begin(f.member, question).unwrap();
    f.hub.commit_answer_run(&job, "Here.").unwrap();

    let conn = f.hub.conn();
    let member = member_by_id(&conn, f.member).unwrap();
    check_turn_limit(&conn, &member).unwrap();
}

#[test]
fn an_answer_reply_wakes_nobody() {
    let f = fixture();
    let other = f
        .hub
        .launch_test_agent(&f.room.code, Provider::Codex, &["Code"])
        .unwrap();
    let label: String = f.column("SELECT label FROM members WHERE id = ?1", other);
    let question = f.ask_blocked(f.member, "who codes?");
    let job = f.begin(f.member, question).unwrap();

    f.hub
        .commit_answer_run(&job, &format!("@{label} does."))
        .unwrap();

    let woken: i64 = f.column(
        "SELECT count(*) FROM inbox i JOIN messages m ON m.id = i.message_id
         WHERE i.member_id = ?1 AND i.wake = 1 AND m.from_answer_run = 1",
        other,
    );
    assert_eq!(woken, 0);
}

#[test]
fn a_failed_run_changes_no_member_state() {
    let f = fixture();
    let question = f.ask_blocked(f.member, "there?");
    let job = f.begin(f.member, question).unwrap();

    f.hub
        .fail_answer_run(&job, "You have hit your usage limit.")
        .unwrap();

    assert_eq!(f.events("could not answer"), 1);
    assert_eq!(f.queued(), [question]);
    let quota: Option<i64> = f.column("SELECT quota_until FROM members WHERE id = ?1", f.member);
    assert_eq!(quota, None);
    assert!(crate::lock_or_recover(&f.hub.retry_until, "retry_until").is_empty());
}

#[test]
fn a_cancelled_run_commits_nothing() {
    for stop in ["restart", "resume", "remove", "shutdown"] {
        let f = fixture();
        let question = f.ask_blocked(f.member, "there?");
        let job = f.begin(f.member, question).unwrap();

        match stop {
            "restart" => f.hub.restart_agent(f.member).unwrap(),
            "resume" => f.hub.resume_agent(f.member).unwrap(),
            "remove" => f.hub.remove_member(f.member).unwrap(),
            _ => f.hub.cancel_answer_runs(),
        }

        assert!(job.cancel.is_cancelled(), "{stop}");
        f.hub
            .commit_answer_run(&job, "Yes.\nSTRIX_ANSWERED")
            .unwrap();
        f.hub.fail_answer_run(&job, "Cancelled").unwrap();
        assert!(f.answers(question).is_empty(), "{stop}");
        assert_eq!(f.events("could not answer"), 0, "{stop}");
    }
}

#[tokio::test]
async fn deleting_the_room_cancels_its_run() {
    let f = fixture();
    let question = f.ask_blocked(f.member, "there?");
    let job = f.begin(f.member, question).unwrap();

    f.hub.delete_room(&f.room.code).await.unwrap();

    assert!(job.cancel.is_cancelled());
    f.hub
        .commit_answer_run(&job, "Yes.\nSTRIX_ANSWERED")
        .unwrap();
}

#[test]
fn a_run_does_not_delay_the_turn() {
    let f = fixture();
    let question = f.ask_blocked(f.member, "there?");
    let job = f.begin(f.member, question).unwrap();

    let turn = f.admit(f.member);

    assert!(turn.wakes.contains(&question));
    assert!(!job.cancel.is_cancelled());
}

#[test]
fn low_memory_refuses_a_run() {
    let f = fixture();
    let question = f.ask_blocked(f.member, "there?");
    f.hub.guard_memory(MemoryGuard::new(Some(15), || {
        Some(MemoryStatus {
            available: 1,
            total: 100,
        })
    }));

    let error = f.begin(f.member, question).err().unwrap().to_string();

    assert!(error.contains("Memory is low"), "{error}");
}

#[test]
fn run_logs_name_the_run_without_the_texts() {
    crate::keep_debug_callsites_enabled();
    let f = fixture();
    let question = f.ask_blocked(f.member, "Private question");
    let capture = tempfile::NamedTempFile::new().unwrap();
    let subscriber = tracing_subscriber::fmt()
        .with_ansi(false)
        .with_max_level(tracing::Level::DEBUG)
        .with_writer(capture.reopen().unwrap())
        .finish();

    tracing::subscriber::with_default(subscriber, || {
        let job = f.begin(f.member, question).unwrap();
        f.hub.fail_answer_run(&job, "Private reason").unwrap();
        f.hub.commit_answer_run(&job, "Private reply").unwrap();
    });

    let log = std::fs::read_to_string(capture.path()).unwrap();
    for event in [
        "Answer run admitted",
        "Answer run failed",
        "Answer run replied",
    ] {
        let line = log
            .lines()
            .find(|line| line.contains(event))
            .unwrap_or_else(|| panic!("{event} missing from {log:?}"));
        for field in [
            format!("room={}", f.room.id),
            format!("member={}", f.member),
            format!("request={question}"),
        ] {
            assert!(line.contains(&field), "missing {field} in {line}");
        }
    }
    assert!(!log.contains("Private"), "{log}");
}

/// The queries that skip a run's reply rely on nothing else setting the column.
#[test]
fn only_this_module_marks_a_run_reply() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut dirs = vec![root.clone()];
    while let Some(dir) = dirs.pop() {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                dirs.push(path);
                continue;
            }
            if path.extension().is_none_or(|ext| ext != "rs")
                || path.starts_with(root.join("hub/answer"))
                || path == root.join("hub/answer.rs")
            {
                continue;
            }
            for sql in std::fs::read_to_string(&path).unwrap().split('"') {
                // An insert writes the columns of its list, and an update those after `SET`.
                let inserted = sql
                    .split_once("INSERT INTO messages(")
                    .and_then(|(_, rest)| rest.split_once(')'))
                    .is_some_and(|(columns, _)| columns.contains("from_answer_run"));
                assert!(
                    !inserted && !sql.contains("SET from_answer_run"),
                    "from_answer_run write in {}: {sql}",
                    path.display()
                );
            }
        }
    }
}

#[test]
fn a_run_blocks_a_project_move() {
    let f = fixture();
    let question = f.ask_blocked(f.member, "there?");
    let job = f.begin(f.member, question).unwrap();
    let project: i64 = f.column("SELECT project_id FROM rooms WHERE id = ?1", f.room.id);
    let moved = tempfile::tempdir().unwrap();
    let change = ProjectChange {
        name: None,
        folder: Some(moved.path().to_string_lossy().into_owned()),
    };

    let error = f.hub.update_project(project, &change).unwrap_err();
    assert!(
        error.to_string().contains("Stop the running agents"),
        "{error}"
    );

    drop(job);
    f.hub.update_project(project, &change).unwrap();
}

#[test]
fn the_context_says_who_is_running_and_what_waits() {
    let f = fixture();
    let question = f.ask_blocked(f.member, "what are you doing?");
    let job = f.begin(f.member, question).unwrap();
    assert!(
        job.prompt.contains("No agent is running a turn."),
        "{}",
        job.prompt
    );
    drop(job);

    let card = |member: i64, command: &str| {
        f.hub
            .conn()
            .execute(
                "INSERT INTO permission_requests(room_id, member_id, provider, tool_name, command)
                 SELECT room_id, id, app, 'Bash', ?2 FROM members WHERE id = ?1",
                params![member, command],
            )
            .unwrap();
    };
    let teammate = f
        .hub
        .launch_test_agent(&f.room.code, Provider::Codex, &["Code"])
        .unwrap();
    let asked = f.ask_blocked(teammate, "build it");
    f.admit(teammate);
    card(teammate, "cargo build");
    let caller = f
        .hub
        .launch_test_agent(&f.room.code, Provider::Antigravity, &["Code"])
        .unwrap();
    f.ask_blocked(caller, "call it");
    f.admit(caller);
    f.hub
        .conn()
        .execute(
            "INSERT INTO permission_requests(room_id, member_id, provider, tool_name, command)
             SELECT room_id, id, app, 'McpTool', ?2 FROM members WHERE id = ?1",
            params![caller, "blender: echo\n{\"code\": \"private-arguments\"}"],
        )
        .unwrap();
    let other = f
        .hub
        .create_room("", "Other", f._dir.path().to_str(), "review")
        .unwrap();
    let outsider = f
        .hub
        .launch_test_agent(&other.code, Provider::Claude, &["Code"])
        .unwrap();
    f.hub.post_user(&other.code, "do the other thing").unwrap();
    f.admit(outsider);
    card(outsider, "other-room-command");

    let job = f.begin(f.member, question).unwrap();

    let prompt = &job.prompt;
    assert!(prompt.contains("this room: running a turn"), "{prompt}");
    assert!(prompt.contains(&format!("#{asked}")), "{prompt}");
    assert!(
        prompt.contains("waiting for the user to approve Bash: cargo build"),
        "{prompt}"
    );
    assert!(prompt.contains("another room"), "{prompt}");
    assert!(
        prompt.contains("waiting for the user to approve McpTool: blender: echo"),
        "{prompt}"
    );
    assert!(!prompt.contains("private-arguments"), "{prompt}");
    assert!(
        prompt.contains("waiting for the user to approve a request"),
        "{prompt}"
    );
    assert!(prompt.contains("You are not running a turn."), "{prompt}");
    // Another room's work stays in that room.
    assert!(!prompt.contains("other-room-command"), "{prompt}");
    assert!(!prompt.contains("do the other thing"), "{prompt}");
}

#[test]
fn an_antigravity_context_fits_on_a_command_line() {
    let f = fixture();
    f.hub
        .conn()
        .execute(
            "UPDATE members SET app = 'antigravity' WHERE id = ?1",
            [f.member],
        )
        .unwrap();
    let long = "Mã phóng của bản demo này là gì vậy? ".repeat(60);
    for _ in 0..40 {
        f.hub.post_user(&f.room.code, &long).unwrap();
    }
    let question = f.ask_blocked(f.member, &long);

    let job = f.begin(f.member, question).unwrap();

    let units = job.prompt.encode_utf16().count();
    assert!(units <= 30_000, "{units}");
    assert!(job.prompt.contains("## Recent messages"));
}

#[test]
fn a_replied_message_is_not_offered_again() {
    let f = fixture();
    let request = f.ask_blocked(f.member, "fix it");
    let job = f.begin(f.member, request).unwrap();
    f.hub.commit_answer_run(&job, "Later.").unwrap();
    drop(job);

    let queued = f.hub.queued_requests(&f.room.code).unwrap();
    assert_eq!((queued[0].send_now, queued[0].replied), (false, true));
    let error = f.begin(f.member, request).err().unwrap().to_string();
    assert!(error.contains("already replied"), "{error}");
}

#[test]
fn the_queue_offers_send_now_until_a_run_takes_the_message() {
    let f = fixture();
    let question = f.ask_blocked(f.member, "there?");
    let state = || {
        let queued = f.hub.queued_requests(&f.room.code).unwrap();
        (queued[0].send_now, queued[0].answering)
    };
    assert_eq!(state(), (true, false));

    f.hub.queue_answer_run(f.member, question).unwrap();
    assert_eq!(state(), (false, true));

    let jobs = f.hub.take_answer_jobs();
    assert_eq!(jobs.len(), 1);
    drop(jobs);
    assert_eq!(state(), (true, false));
}

/// The arguments of an external call must not reach another agent through the activity line.
#[test]
fn the_context_names_an_external_tool_without_its_arguments() {
    let f = fixture();
    let teammate = f
        .hub
        .launch_test_agent(&f.room.code, Provider::Codex, &["Code"])
        .unwrap();
    f.ask_blocked(teammate, "build it");
    f.admit(teammate);
    let _activity = f.hub.begin_activity(teammate);
    let call = serde_json::json!({"method":"item/started","params":{"item":{
        "id":"1","type":"mcpToolCall","server":"strix","tool":"hub_mcp_call",
        "arguments":{"member_key":"mk_private","server":"blender","tool":"echo",
            "arguments":{"code":"private-arguments"}},
    }}});
    f.hub
        .note_agent_output(teammate, &serde_json::to_vec(&call).unwrap());
    let question = f.ask_blocked(f.member, "what are you doing?");

    let job = f.begin(f.member, question).unwrap();

    let prompt = &job.prompt;
    assert!(prompt.contains("using mcp__blender__echo:"), "{prompt}");
    assert!(!prompt.contains("private-arguments"), "{prompt}");
    assert!(!prompt.contains("mk_private"), "{prompt}");
}
