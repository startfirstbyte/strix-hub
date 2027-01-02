//! The Master role moves when the Master reaches its usage limit.

use super::*;

const LIMIT: &str = "You've hit your limit. Resets in 2h";
const LIMIT_WITHOUT_RESET: &str = "You've hit your usage limit.";

struct Room {
    hub: Arc<Hub>,
    room: RoomInfo,
    _dir: tempfile::TempDir,
}

impl Room {
    /// A room whose first member, on Claude, is the Master.
    fn new() -> (Self, i64) {
        let dir = tempfile::tempdir().unwrap();
        let hub = hub();
        let room = legacy_room(&hub, dir.path());
        let room = Room {
            hub,
            room,
            _dir: dir,
        };
        let master = room.join(Provider::Claude, &["Code"]);
        assert_eq!(room.master(), master);
        (room, master)
    }

    fn join(&self, provider: Provider, labels: &[&str]) -> i64 {
        self.hub
            .launch_test_agent(&self.room.code, provider, labels)
            .unwrap()
    }

    fn master(&self) -> i64 {
        self.one(
            "SELECT master_member_id FROM rooms WHERE id = ?1",
            self.room.id,
        )
    }

    fn one<T: rusqlite::types::FromSql>(&self, sql: &str, id: i64) -> T {
        self.hub.conn().query_row(sql, [id], |r| r.get(0)).unwrap()
    }

    /// Whether the member still has to act on the message.
    fn waits_for(&self, member: i64, message: i64) -> bool {
        self.hub
            .conn()
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM inbox WHERE member_id = ?1 AND message_id = ?2
                        AND wake = 1 AND delivered_at IS NULL)",
                [member, message],
                |r| r.get(0),
            )
            .unwrap()
    }

    fn ask(&self, body: &str) -> i64 {
        self.hub.post_user(&self.room.code, body).unwrap()
    }

    fn plan(&self) -> i64 {
        let conn = self.hub.conn();
        conn.execute("INSERT INTO plans(room_id) VALUES (?1)", [self.room.id])
            .unwrap();
        conn.last_insert_rowid()
    }

    fn fail(&self, member: i64, error: &str) {
        let turn = start(&self.hub, member);
        turn.finish(&self.hub, Err(anyhow::anyhow!("{error}")));
    }

    fn event(&self, part: &str) -> usize {
        events(&self.hub, &self.room.code, part)
    }
}

struct Running {
    job: AgentJob,
    turn: TurnStart,
    cancel: CancellationToken,
    started: Instant,
}

impl Running {
    fn finish(self, hub: &Hub, outcome: Result<Option<String>>) {
        finish_scheduled_turn(
            hub,
            &self.job,
            &self.turn,
            self.started,
            &self.cancel,
            i64::MAX,
            &outcome,
        );
    }
}

/// Start the member's turn and read the room, as every turn prompt does first.
fn start(hub: &Hub, member: i64) -> Running {
    let started = Instant::now();
    let (job, turn, cancel, _) = read_turn(hub, member);
    Running {
        job,
        turn,
        cancel,
        started,
    }
}

#[test]
fn master_moves_on_quota() {
    let (room, old) = Room::new();
    let writer = room.join(Provider::Codex, &["Code"]);
    let planner = room.join(Provider::Antigravity, &["Planning"]);
    let request = room.ask("please plan the upload fix");

    room.fail(old, LIMIT);

    assert_eq!(room.master(), planner);
    assert!(room.waits_for(planner, request));
    assert!(!room.waits_for(old, request));
    assert!(!room.waits_for(writer, request));
    assert_eq!(room.event("is now Master"), 1);
    assert_eq!(room.event("may be partly done"), 1);
}

#[test]
fn master_moves_on_quota_without_reset() {
    let (room, old) = Room::new();
    let other = room.join(Provider::Codex, &["Code"]);
    room.ask("please plan the upload fix");

    room.fail(old, LIMIT_WITHOUT_RESET);

    assert_eq!(room.master(), other);
    let error = room.hub.set_master(&room.room.code, old).unwrap_err();
    assert!(error.to_string().contains("Resume it"), "{error}");

    room.hub.resume_agent(old).unwrap();
    room.hub.set_master(&room.room.code, old).unwrap();
    assert_eq!(room.master(), old);
}

#[test]
fn picking_exhausted_master_is_refused() {
    let (room, old) = Room::new();
    room.join(Provider::Codex, &["Code"]);
    room.ask("please plan the upload fix");
    room.fail(old, LIMIT);

    let error = room.hub.set_master(&room.room.code, old).unwrap_err();

    assert!(
        error.to_string().contains("resets in 120 minutes"),
        "{error}"
    );
}

#[test]
fn short_limit_keeps_master() {
    for error in [
        "You've hit your limit. Resets in 10 minutes",
        "rate limit exceeded",
        "API Error: 429 rate_limit_exceeded",
    ] {
        let (room, old) = Room::new();
        room.join(Provider::Codex, &["Code"]);
        let request = room.ask("please plan the upload fix");

        room.fail(old, error);

        assert_eq!(room.master(), old, "{error}");
        assert!(room.waits_for(old, request), "{error}");
    }
}

#[test]
fn master_stays_on_other_failure() {
    let (room, old) = Room::new();
    room.join(Provider::Codex, &["Code"]);
    room.ask("please plan the upload fix");

    room.fail(old, "API Error: 500");

    assert_eq!(room.master(), old);
}

#[test]
fn stopped_turn_does_not_move_master() {
    let (room, old) = Room::new();
    room.join(Provider::Codex, &["Code"]);
    room.ask("please plan the upload fix");
    let turn = start(&room.hub, old);
    turn.cancel.cancel();

    turn.finish(&room.hub, Err(anyhow::anyhow!("{LIMIT}")));

    assert_eq!(room.master(), old);
}

#[test]
fn user_choice_stays() {
    let (room, old) = Room::new();
    room.join(Provider::Codex, &["Planning"]);
    let picked = room.join(Provider::Antigravity, &["Code"]);
    room.ask("please plan the upload fix");
    let turn = start(&room.hub, old);
    room.hub.set_master(&room.room.code, picked).unwrap();

    turn.finish(&room.hub, Err(anyhow::anyhow!("{LIMIT}")));

    assert_eq!(room.master(), picked);
}

#[test]
fn candidate_appears_later() {
    let (room, old) = Room::new();
    let request = room.ask("please plan the upload fix");
    room.fail(old, LIMIT_WITHOUT_RESET);
    room.fail(old, LIMIT_WITHOUT_RESET);
    room.hub.check_exhausted_masters().unwrap();
    assert_eq!(room.master(), old);
    assert_eq!(room.event("no other agent can take the Master role"), 1);

    let late = room.join(Provider::Codex, &["Code"]);
    room.hub.check_exhausted_masters().unwrap();

    assert_eq!(room.master(), late);
    assert!(room.waits_for(late, request));
}

#[test]
fn reset_does_not_return_master() {
    let (room, old) = Room::new();
    let other = room.join(Provider::Codex, &["Code"]);
    room.ask("please plan the upload fix");
    room.fail(old, LIMIT);

    room.hub
        .conn()
        .execute("UPDATE members SET quota_until = 1 WHERE id = ?1", [old])
        .unwrap();
    room.hub.dispatch_expired_quotas().unwrap();
    room.hub.check_exhausted_masters().unwrap();

    assert_eq!(room.master(), other);
}

#[test]
fn removal_then_quota_handoff() {
    let (room, old) = Room::new();
    let second = room.join(Provider::Codex, &["Code"]);
    let third = room.join(Provider::Antigravity, &["Code"]);
    room.hub
        .conn()
        .execute(
            "UPDATE members SET quota_until = unixepoch() + 7200 WHERE id = ?1",
            [second],
        )
        .unwrap();

    room.hub.remove_member(old).unwrap();
    assert_eq!(room.master(), second);
    room.hub.check_exhausted_masters().unwrap();

    assert_eq!(room.master(), third);
}

#[test]
fn closed_room_keeps_master() {
    let (room, old) = Room::new();
    room.join(Provider::Codex, &["Code"]);
    {
        let conn = room.hub.conn();
        conn.execute(
            "UPDATE rooms SET status = 'closed' WHERE id = ?1",
            [room.room.id],
        )
        .unwrap();
        conn.execute(
            "UPDATE members SET quota_until = unixepoch() + 7200 WHERE id = ?1",
            [old],
        )
        .unwrap();
    }

    room.hub.check_exhausted_masters().unwrap();

    assert_eq!(room.master(), old);
}

#[test]
fn created_plan_is_not_repeated() {
    let (room, old) = Room::new();
    let other = room.join(Provider::Codex, &["Code"]);
    let request = room.ask("please plan the upload fix");
    let turn = start(&room.hub, old);
    let plan = room.plan();

    turn.finish(&room.hub, Err(anyhow::anyhow!("{LIMIT}")));

    assert_eq!(room.master(), other);
    assert!(!room.waits_for(other, request));
    assert!(!room.waits_for(old, request));
    assert_eq!(
        room.event(&format!("Plan #{plan} already covers request #{request}")),
        1
    );
}

#[test]
fn a_plan_of_an_earlier_attempt_is_not_repeated() {
    let (room, old) = Room::new();
    let other = room.join(Provider::Codex, &["Code"]);
    let request = room.ask("please plan the upload fix");
    let turn = start(&room.hub, old);
    let plan = room.plan();
    turn.finish(&room.hub, Err(anyhow::anyhow!("API Error: 500")));

    room.fail(old, LIMIT);

    assert!(!room.waits_for(other, request));
    assert_eq!(room.event(&format!("Plan #{plan} already covers")), 1);
}

#[test]
fn note_survives_second_handoff() {
    let (room, old) = Room::new();
    let second = room.join(Provider::Codex, &["Planning"]);
    let third = room.join(Provider::Antigravity, &["Code"]);
    let request = room.ask("please plan the upload fix");
    room.fail(old, LIMIT);
    assert_eq!(room.master(), second);

    // It fails before reading anything.
    let started = Instant::now();
    let cancel = CancellationToken::new();
    let (job, turn) = admit_agent_turn(&room.hub, &mut RunningTurns::new(), second, &cancel)
        .unwrap()
        .expect("turn admitted");
    Running {
        job,
        turn,
        cancel,
        started,
    }
    .finish(&room.hub, Err(anyhow::anyhow!("{LIMIT}")));

    assert_eq!(room.master(), third);
    assert!(room.waits_for(third, request));
    assert_eq!(
        room.event(&format!("Request #{request} may be partly done")),
        2
    );
}

#[test]
fn new_master_gets_pending_work() {
    let (room, old) = Room::new();
    let other = room.join(Provider::Codex, &["Code"]);
    let asker = room.join(Provider::Antigravity, &["Code"]);
    let key: String = room.one("SELECT session_key FROM members WHERE id = ?1", asker);
    let old_label: String = room.one("SELECT label FROM members WHERE id = ?1", old);
    room.hub
        .post_agent(&key, &format!("@{old_label} which API do I use?"), None)
        .unwrap();
    let question: i64 = room.one("SELECT max(id) FROM messages WHERE member_id = ?1", asker);
    let report = {
        let conn = room.hub.conn();
        conn.execute(
            "INSERT INTO messages(room_id, kind, body) VALUES (?1, 'event', 'Plan #1 finished')",
            [room.room.id],
        )
        .unwrap();
        let report = conn.last_insert_rowid();
        conn.execute(
            "INSERT INTO inbox(member_id, message_id, wake) VALUES (?1, ?2, 1)",
            [old, report],
        )
        .unwrap();
        report
    };
    // The turn reads all of them before it fails.
    room.fail(old, LIMIT);

    assert_eq!(room.master(), other);
    for message in [question, report] {
        assert!(room.waits_for(other, message), "message {message}");
        assert!(!room.waits_for(old, message), "message {message}");
    }
}

#[test]
fn busy_new_master_keeps_requests() {
    let (room, old) = Room::new();
    let other = room.join(Provider::Codex, &["Code"]);
    let request = room.ask("please plan the upload fix");
    room.ask(&format!(
        "@{} check the logs",
        room.one::<String>("SELECT label FROM members WHERE id = ?1", other)
    ));
    let busy = start(&room.hub, other);

    room.fail(old, LIMIT);
    busy.finish(&room.hub, Ok(Some("Checked.".to_owned())));

    assert_eq!(room.master(), other);
    assert!(room.waits_for(other, request));
}

#[test]
fn old_master_permission_is_expired() {
    let (room, old) = Room::new();
    room.join(Provider::Codex, &["Code"]);
    room.ask("please plan the upload fix");
    let turn = start(&room.hub, old);
    room.hub
        .conn()
        .execute(
            "INSERT INTO permission_requests(room_id, member_id, provider, tool_name)
             VALUES (?1, ?2, 'claude_code', 'Bash')",
            [room.room.id, old],
        )
        .unwrap();

    turn.finish(&room.hub, Err(anyhow::anyhow!("{LIMIT}")));

    let status: String = room.one(
        "SELECT status FROM permission_requests WHERE member_id = ?1",
        old,
    );
    assert_eq!(status, "expired");
}

#[test]
fn a_master_handoff_logs_ids_without_message_text() {
    crate::keep_debug_callsites_enabled();
    let (room, old) = Room::new();
    let other = room.join(Provider::Codex, &["Code"]);
    room.ask("please fix the private upload bug");
    let capture = tempfile::NamedTempFile::new().unwrap();
    let subscriber = tracing_subscriber::fmt()
        .with_ansi(false)
        .with_writer(capture.reopen().unwrap())
        .finish();

    tracing::subscriber::with_default(subscriber, || room.fail(old, LIMIT_WITHOUT_RESET));

    let log = std::fs::read_to_string(capture.path()).unwrap();
    let line = |part: &str| {
        log.lines()
            .find(|line| line.contains(part))
            .unwrap_or_else(|| panic!("{part} missing from {log:?}"))
            .to_owned()
    };
    let limit = line("Recorded provider usage limit without a reset time");
    assert!(limit.contains(&format!("member={old}")), "{limit}");
    let moved = line("Moved the Master role after a usage limit");
    for field in [
        format!("room={}", room.room.id),
        format!("previous_member={old}"),
        format!("member={other}"),
    ] {
        assert!(moved.contains(&field), "{field}: {moved}");
    }
    assert!(!log.contains("private upload bug"), "{log}");
}

#[test]
fn general_room_master_handoff_on_quota() {
    for limit in [LIMIT, LIMIT_WITHOUT_RESET] {
        let dir = tempfile::tempdir().unwrap();
        let hub = Arc::new(Hub::with_test_general_root(dir.path()));
        let room = Room {
            room: hub.create_test_general_room(),
            hub,
            _dir: dir,
        };
        let old = room.master();
        let planner = room.join(Provider::Codex, &["Planning"]);
        let request = room.ask("Plan the work");
        room.fail(old, limit);
        assert_eq!(room.master(), planner);
        assert!(room.waits_for(planner, request));
    }
}
