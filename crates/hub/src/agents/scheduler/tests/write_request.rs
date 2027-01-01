//! A chat turn starts read-only, and `hub_request_write` runs its request again as a writer.

use super::*;
use crate::agents::TurnAccess;

const PRIVATE_REQUEST: &str = "please fix the private upload bug";
const RATE_LIMIT: &str = "You've hit your limit. Resets in 2h";

pub(super) struct Room {
    pub(super) hub: Arc<Hub>,
    pub(super) room: RoomInfo,
    pub(super) dir: tempfile::TempDir,
}

/// One admitted turn, with what finishing it needs.
pub(super) struct Turn {
    pub(super) job: AgentJob,
    pub(super) start: TurnStart,
    pub(super) cancel: CancellationToken,
    pub(super) started: Instant,
}

impl Room {
    pub(super) fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let hub = hub();
        let room = legacy_room(&hub, dir.path());
        Self { hub, room, dir }
    }

    /// A room on a database file, so that `restart` can open it again.
    pub(super) fn stored() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let hub = stored_hub(dir.path());
        let room = legacy_room(&hub, dir.path());
        Self { hub, room, dir }
    }

    /// Stop the Hub and start it again, as at app start.
    pub(super) fn restart(&mut self) {
        self.hub = stored_hub(self.dir.path());
        self.hub.reset_interrupted_turns().unwrap();
    }

    /// A room with one Claude member on `labels`.
    pub(super) fn with_member(labels: &[&str]) -> (Self, i64) {
        let room = Self::new();
        let member = room.join(Provider::Claude, labels);
        (room, member)
    }

    pub(super) fn join(&self, provider: Provider, labels: &[&str]) -> i64 {
        self.hub
            .launch_test_agent(&self.room.code, provider, labels)
            .unwrap()
    }

    pub(super) fn key(&self, member: i64) -> String {
        self.hub
            .conn()
            .query_row(
                "SELECT session_key FROM members WHERE id = ?1",
                [member],
                |row| row.get(0),
            )
            .unwrap()
    }

    pub(super) fn ask(&self, body: &str) -> i64 {
        self.hub.post_user(&self.room.code, body).unwrap()
    }

    /// A turn writes in this room.
    pub(super) fn writer(&self) -> RunningTurns {
        RunningTurns::from([(-1, (self.room.id, true))])
    }

    pub(super) fn try_admit(&self, member: i64, mut running: RunningTurns) -> Option<Turn> {
        let cancel = CancellationToken::new();
        let started = Instant::now();
        let (job, start) = admit_agent_turn(&self.hub, &mut running, member, &cancel).unwrap()?;
        Some(Turn {
            job,
            start,
            cancel,
            started,
        })
    }

    pub(super) fn admit(&self, member: i64) -> Turn {
        self.try_admit(member, RunningTurns::new())
            .expect("turn admitted")
    }

    pub(super) fn finish(&self, turn: &Turn, outcome: Result<Option<String>>) {
        finish_scheduled_turn(
            &self.hub,
            &turn.job,
            &turn.start,
            turn.started,
            &turn.cancel,
            i64::MAX,
            &outcome,
        );
    }

    pub(super) fn succeed(&self, turn: &Turn) {
        self.finish(turn, Ok(Some("I will fix it.".to_owned())));
    }

    pub(super) fn request_write(&self, turn: &Turn) {
        self.hub
            .request_write(&turn.job.key, "the fix changes a file")
            .unwrap();
    }

    pub(super) fn pending(&self, member: i64, message: i64) -> bool {
        self.hub
            .conn()
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM inbox WHERE member_id = ?1 AND message_id = ?2
                        AND wake = 1 AND delivered_at IS NULL)",
                [member, message],
                |row| row.get(0),
            )
            .unwrap()
    }

    pub(super) fn write_requests(&self) -> Vec<(i64, i64)> {
        let mut requests: Vec<_> =
            crate::lock_or_recover(&self.hub.write_requests, "write_requests")
                .iter()
                .copied()
                .collect();
        requests.sort_unstable();
        requests
    }

    pub(super) fn events(&self, part: &str) -> usize {
        events(&self.hub, &self.room.code, part)
    }

    /// Give the member an event of the Hub, as a permission grant or a notice does.
    pub(super) fn hub_event(&self, member: i64, body: &str) {
        let conn = self.hub.conn();
        conn.execute(
            "INSERT INTO messages(room_id, kind, body) VALUES (?1, 'event', ?2)",
            params![self.room.id, body],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO inbox(member_id, message_id, wake) VALUES (?1, last_insert_rowid(), 1)",
            [member],
        )
        .unwrap();
    }

    /// Run the member's assignment turn, which ends by asking the user. The member must be the
    /// Master. With no `waiting_on`, the wait is cleared and the task just stays open.
    pub(super) fn running_task(&self, member: i64, waiting_on: Option<&str>) -> i64 {
        let task = crate::tasks::TaskSpec {
            ref_id: None,
            label: "Planning".into(),
            provider: Some("claude".into()),
            title: "Plan the fix".into(),
            brief: None,
            after: None,
        };
        self.hub.create_tasks(&self.key(member), &[task]).unwrap();
        self.hub.dispatch_for_test(&self.room.code);
        let turn = self.admit(member);
        let id = turn.start.exec_task_id.expect("the assignment turn");
        self.finish(&turn, Ok(Some("ASK which option?".to_owned())));
        if waiting_on.is_none() {
            self.hub
                .conn()
                .execute("UPDATE tasks SET waiting_on = NULL WHERE id = ?1", [id])
                .unwrap();
        }
        id
    }
}

fn stored_hub(dir: &Path) -> Arc<Hub> {
    let database = dir.join("strix.db");
    Arc::new(Hub::new(crate::db::open(&database).unwrap()))
}

fn assert_reads_first(turn: &Turn) {
    assert_eq!(turn.job.turn_access, Some(TurnAccess::Read));
    assert_eq!(turn.start.access, Some(TurnAccess::Read));
    assert!(!turn.job.can_write && turn.job.can_request_write);
}

pub(super) fn assert_writes(turn: &Turn) {
    assert_eq!(turn.job.turn_access, Some(TurnAccess::Write));
    assert_eq!(turn.start.access, Some(TurnAccess::Write));
    assert!(turn.job.can_write && !turn.job.can_request_write);
}

#[test]
fn a_chat_turn_reads_first() {
    let (room, claude) = Room::with_member(&["Code"]);
    room.ask("what does this do?");
    let mut running = RunningTurns::new();
    let (job, turn) = admit_agent_turn(&room.hub, &mut running, claude, &CancellationToken::new())
        .unwrap()
        .expect("turn admitted");

    assert_eq!(job.turn_access, Some(TurnAccess::Read));
    assert_eq!(turn.access, Some(TurnAccess::Read));
    assert!(!job.can_write && job.can_request_write);
    assert_eq!(running[&claude], (room.room.id, false), "no writer lock");
    assert!(!room.hub.label_writer(&room.hub.conn(), claude).unwrap());
}

#[test]
fn a_blocked_chat_turn_starts_as_a_read_turn() {
    let (room, claude) = Room::with_member(&["Code"]);
    room.ask("what does this do?");

    let turn = room
        .try_admit(claude, room.writer())
        .expect("a read turn does not wait");

    assert_reads_first(&turn);
    assert_eq!(room.events("is waiting"), 0);
}

#[test]
fn a_read_first_answer_delivers_the_request() {
    let (room, claude) = Room::with_member(&["Code"]);
    let request = room.ask("what does this do?");
    let turn = room.admit(claude);
    room.hub.read(&turn.job.key).unwrap();

    room.succeed(&turn);

    assert!(!room.pending(claude, request));
    assert!(room.hub.agents_with_work_after(0).unwrap().is_empty());
    assert!(room.write_requests().is_empty());
}

#[test]
fn a_write_request_queues_the_same_message() {
    let (room, claude) = Room::with_member(&["Code"]);
    let first = room.ask("fix the upload bug");
    let second = room.ask("and the download bug");
    let turn = room.admit(claude);
    room.hub.read(&turn.job.key).unwrap();
    room.hub
        .conn()
        .execute(
            "UPDATE members SET exhausted_until = unixepoch() + 60 WHERE id = ?1",
            [claude],
        )
        .unwrap();
    room.request_write(&turn);

    // Without a reply, so only the write request can keep the notice away.
    room.finish(&turn, Ok(None));

    assert!(room.pending(claude, first) && room.pending(claude, second));
    assert_eq!(room.write_requests(), [(claude, first), (claude, second)]);
    assert_eq!(room.events("finished without a reply"), 0);
    let exhausted: Option<i64> = room
        .hub
        .conn()
        .query_row(
            "SELECT exhausted_until FROM members WHERE id = ?1",
            [claude],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(exhausted, None, "the turn still succeeded");
    assert_eq!(room.hub.agents_with_work().unwrap(), [claude]);

    assert!(room.try_admit(claude, room.writer()).is_none());
    assert_eq!(room.events("is waiting"), 1);
    let writing = room.admit(claude);
    assert_writes(&writing);
    room.succeed(&writing);
    assert!(!room.pending(claude, first) && !room.pending(claude, second));

    // The next request reads first again.
    room.ask("thanks, what changed?");
    assert_reads_first(&room.admit(claude));
}

#[test]
fn a_waiting_writer_does_not_read_first_again() {
    let (room, claude) = Room::with_member(&["Code"]);
    room.ask("fix the upload bug");
    let turn = room.admit(claude);
    room.request_write(&turn);
    room.succeed(&turn);
    assert!(room.try_admit(claude, room.writer()).is_none());

    // A newer message joins the turn that waits.
    room.ask("and hurry");

    assert!(room.try_admit(claude, room.writer()).is_none());
    assert_writes(&room.admit(claude));
}

#[test]
fn a_failed_read_first_turn_retries_as_a_writer() {
    // The request was only in the wakes, or the agent had also read it.
    for read in [false, true] {
        let (room, claude) = Room::with_member(&["Code"]);
        let request = room.ask("fix the upload bug");
        let turn = room.admit(claude);
        if read {
            room.hub.read(&turn.job.key).unwrap();
        }

        room.finish(&turn, Err(anyhow::anyhow!("API Error: 500")));

        assert!(room.pending(claude, request), "read: {read}");
        assert_eq!(room.write_requests(), [(claude, request)], "read: {read}");
        assert!(room.try_admit(claude, room.writer()).is_none());
        assert_writes(&room.admit(claude));
    }
}

#[test]
fn a_new_master_starts_without_the_write_request() {
    let room = Room::new();
    let claude = room.join(Provider::Claude, &["Code"]);
    let codex = room.join(Provider::Codex, &["Code"]);
    let request = room.ask("fix the upload bug");
    let turn = room.admit(claude);

    room.finish(&turn, Err(anyhow::anyhow!(RATE_LIMIT)));

    assert!(room.write_requests().is_empty());
    assert!(room.pending(codex, request), "the role moved with the work");
    assert_reads_first(&room.admit(codex));
}

#[test]
fn a_master_that_gets_the_request_back_reads_first_again() {
    let room = Room::new();
    let claude = room.join(Provider::Claude, &["Code"]);
    let codex = room.join(Provider::Codex, &["Code"]);
    let request = room.ask("fix the upload bug");
    let turn = room.admit(claude);
    room.finish(&turn, Err(anyhow::anyhow!(RATE_LIMIT)));
    let second = room.admit(codex);
    room.hub
        .conn()
        .execute(
            "UPDATE members SET quota_until = NULL, exhausted_until = NULL WHERE id = ?1",
            [claude],
        )
        .unwrap();

    room.finish(&second, Err(anyhow::anyhow!(RATE_LIMIT)));

    assert!(room.pending(claude, request), "the role came back");
    assert_reads_first(&room.admit(claude));
}

#[test]
fn a_handoff_outside_a_turn_forgets_the_write_requests() {
    let room = Room::new();
    let claude = room.join(Provider::Claude, &["Code"]);
    room.join(Provider::Codex, &["Code"]);
    room.ask("fix the upload bug");
    let turn = room.admit(claude);
    room.request_write(&turn);
    room.succeed(&turn);
    assert!(!room.write_requests().is_empty());
    room.hub
        .conn()
        .execute(
            "UPDATE members SET exhausted_until = unixepoch() + 3600 WHERE id = ?1",
            [claude],
        )
        .unwrap();

    room.hub.check_exhausted_masters().unwrap();

    assert!(room.write_requests().is_empty());
}

#[test]
fn a_failed_read_only_task_turn_records_no_write_request() {
    let (room, claude) = Room::with_member(&["Planning"]);
    room.running_task(claude, Some("user"));
    room.ask("use the second option");
    let turn = room.admit(claude);
    assert!(turn.start.exec_task_id.is_some());

    room.finish(&turn, Err(anyhow::anyhow!("API Error: 500")));

    assert!(room.write_requests().is_empty());
}

#[test]
fn a_stopped_read_first_turn_delivers_nothing() {
    for read in [false, true] {
        let (room, claude) = Room::with_member(&["Code"]);
        let request = room.ask("fix the upload bug");
        let turn = room.admit(claude);
        if read {
            room.hub.read(&turn.job.key).unwrap();
        }
        room.request_write(&turn);

        room.hub.stop_agent(claude);
        turn.cancel.cancel();
        room.succeed(&turn);

        // As for any stopped turn: what it read stays delivered, the rest waits.
        assert_eq!(room.pending(claude, request), !read, "read: {read}");
        assert!(room.write_requests().is_empty(), "read: {read}");
    }
}

#[test]
fn a_restart_redelivers_the_request() {
    for reopen in [Hub::restart_agent, Hub::resume_agent] {
        let (room, claude) = Room::with_member(&["Code"]);
        let request = room.ask("fix the upload bug");
        let turn = room.admit(claude);
        room.hub.read(&turn.job.key).unwrap();
        room.request_write(&turn);

        reopen(&room.hub, claude).unwrap();
        turn.cancel.cancel();
        room.finish(&turn, Err(anyhow::anyhow!("Cancelled")));

        assert!(room.pending(claude, request));
        assert!(room.write_requests().is_empty());
        assert_reads_first(&room.admit(claude));
    }
}

#[test]
fn a_follow_up_is_redelivered_with_the_request() {
    for read in [true, false] {
        let (room, claude) = Room::with_member(&["Code"]);
        let request = room.ask("fix the upload bug");
        let turn = room.admit(claude);
        room.hub.read(&turn.job.key).unwrap();
        let follow_up = room.ask("also the download bug");
        if read {
            room.hub.read(&turn.job.key).unwrap();
        }
        room.request_write(&turn);

        room.succeed(&turn);

        assert!(
            room.pending(claude, request) && room.pending(claude, follow_up),
            "read: {read}"
        );
        assert_eq!(
            room.write_requests().contains(&(claude, follow_up)),
            read,
            "an unread follow-up has no request of its own"
        );
        assert!(room.try_admit(claude, room.writer()).is_none());
        assert_writes(&room.admit(claude));
    }
}

#[test]
fn another_turn_leaves_a_write_request_alone() {
    let (room, claude) = Room::with_member(&["Code"]);
    let codex = room.join(Provider::Codex, &["Code"]);
    let request = room.ask("@Claude fix the upload bug");
    let turn = room.admit(claude);
    room.request_write(&turn);
    room.succeed(&turn);
    room.hub
        .post_agent(&room.key(claude), "@Codex check the logs", None)
        .unwrap();

    let other = room.admit(codex);
    assert_eq!(other.job.turn_access, Some(TurnAccess::Read));
    assert!(!other.job.can_request_write);
    room.succeed(&other);

    assert!(room.pending(claude, request));
    assert_eq!(room.write_requests(), [(claude, request)]);
    assert!(!room.pending(codex, request));
}

#[test]
fn agent_and_hub_wakes_do_not_fall_back() {
    let (room, claude) = Room::with_member(&["Code"]);
    let codex = room.join(Provider::Codex, &["Code"]);
    room.hub
        .post_agent(&room.key(claude), "@Codex check the logs", None)
        .unwrap();
    let mention = room.admit(codex);
    assert_eq!(mention.job.turn_access, Some(TurnAccess::Read));
    assert!(!mention.job.can_request_write);
    room.succeed(&mention);

    room.hub_event(codex, "Codex can continue.");
    let notice = room.admit(codex);
    assert_eq!(notice.job.turn_access, Some(TurnAccess::Read));
    assert!(!notice.job.can_request_write);
    room.succeed(&notice);

    let task = crate::tasks::TaskSpec {
        ref_id: None,
        label: "Code".into(),
        provider: Some("codex".into()),
        title: "Fix it".into(),
        brief: None,
        after: None,
    };
    room.hub.create_tasks(&room.key(claude), &[task]).unwrap();
    room.hub.dispatch_for_test(&room.room.code);
    // A task turn keeps the access of its label, also when the user's message woke it.
    room.ask("@Codex go on");
    let task_turn = room.admit(codex);
    assert!(task_turn.start.exec_task_id.is_some());
    assert_writes(&task_turn);
}

#[test]
fn a_grant_wake_waits_for_the_lock() {
    for with_chat in [false, true] {
        let (room, claude) = Room::with_member(&["Code"]);
        if with_chat {
            room.ask("go on");
        }
        room.hub_event(claude, "Granted permission for `Bash` to Claude.");

        assert!(room.try_admit(claude, room.writer()).is_none());
        assert_writes(&room.admit(claude));
    }
}

#[test]
fn only_a_user_read_turn_can_request_write() {
    let (room, claude) = Room::with_member(&["Code"]);
    let codex = room.join(Provider::Codex, &["Code"]);
    let refused = |member: i64| {
        room.hub
            .request_write(&room.key(member), "it needs a file change")
            .unwrap_err()
            .to_string()
    };
    let cannot = "This turn cannot request write access.";
    assert_eq!(refused(claude), cannot, "no turn");

    room.hub
        .post_agent(&room.key(claude), "@Codex check the logs", None)
        .unwrap();
    room.admit(codex);
    assert_eq!(refused(codex), cannot, "no user message woke it");

    room.hub_event(claude, "Granted permission for `Bash` to Claude.");
    let writing = room.admit(claude);
    assert_eq!(refused(claude), cannot, "it writes already");
    room.succeed(&writing);

    room.ask("@Claude plan the fix");
    let turn = room.admit(claude);
    assert!(turn.job.is_master);
    let blank = room.hub.request_write(&turn.job.key, "  \n").unwrap_err();
    assert!(blank.to_string().contains("Say why"), "{blank}");
    let posted = room.hub.messages(&room.room.code, 0).unwrap().len();
    room.request_write(&turn);
    room.request_write(&turn);
    assert_eq!(
        room.hub.messages(&room.room.code, 0).unwrap().len(),
        posted,
        "no room event"
    );
    let task = crate::tasks::TaskSpec {
        ref_id: None,
        label: "Code".into(),
        provider: Some("claude".into()),
        title: "Fix it".into(),
        brief: None,
        after: None,
    };
    // Refused where the plan is inserted, under the lock that `request_write` takes.
    let plan = room.hub.create_tasks(&turn.job.key, &[task]).unwrap_err();
    assert!(
        plan.to_string().contains("Create the plan in that turn"),
        "{plan}"
    );
    room.hub
        .conn()
        .execute("INSERT INTO plans(room_id) VALUES (?1)", [room.room.id])
        .unwrap();
    assert_eq!(refused(claude), cannot, "the second run would plan twice");
}

#[tokio::test]
async fn a_read_first_turn_without_a_read_profile_writes() {
    let (room, claude) = Room::with_member(&["Code"]);
    let request = room.ask("what does this do?");
    let turn = room.admit(claude);
    // Without Claude Code, preparing the read profile fails.
    let mut eng = engine(room.dir.path());
    eng.claude = None;

    let outcome =
        crate::agents::run_agent_turn(&room.hub, &eng, &turn.job, turn.cancel.clone()).await;
    assert!(matches!(outcome, Ok(None)), "{outcome:?}");
    room.finish(&turn, outcome);

    assert!(room.pending(claude, request));
    assert_eq!(room.events("could not run"), 0);
    assert_eq!(room.events("finished without a reply"), 0);
    let writing = room.admit(claude);
    assert_writes(&writing);
    // A writer that cannot start fails as before.
    let outcome =
        crate::agents::run_agent_turn(&room.hub, &eng, &writing.job, writing.cancel.clone()).await;
    assert!(outcome.is_err(), "{outcome:?}");
}

#[test]
fn a_read_first_turn_waits_for_a_read_slot() {
    let (room, claude) = Room::with_member(&["Code"]);
    room.ask("what does this do?");
    let readers: RunningTurns = (0..MAX_READ_TURNS)
        .map(|n| (-1 - n as i64, (-1 - n as i64, false)))
        .collect();

    assert!(room.try_admit(claude, readers).is_none());
    assert_reads_first(&room.admit(claude));
}

#[test]
fn agy_with_project_programs_does_not_read_first() {
    let room = Room::new();
    let agy = room.join(Provider::Antigravity, &["Code"]);
    let customizations = room.dir.path().join(".agents");
    std::fs::create_dir_all(&customizations).unwrap();
    std::fs::write(customizations.join("mcp_config.json"), "{}").unwrap();
    room.ask("what does this do?");

    assert!(room.try_admit(agy, room.writer()).is_none());
    let turn = room.admit(agy);
    assert_writes(&turn);
    room.succeed(&turn);

    std::fs::remove_file(customizations.join("mcp_config.json")).unwrap();
    room.ask("and now?");
    assert_reads_first(&room.admit(agy));
}

#[test]
fn a_read_first_turn_takes_no_full_access() {
    let (room, claude) = Room::with_member(&["Code"]);
    room.hub.grant_full_access(&room.room.code).unwrap();
    room.ask("fix the upload bug");

    let turn = room.admit(claude);

    assert_reads_first(&turn);
    assert_ne!(
        turn.job.permission_mode,
        Some(RoomPermissionMode::FullAccess)
    );
    assert!(!room.hub.holds_full_access(room.room.id, claude));
    room.request_write(&turn);
    room.succeed(&turn);
    let writing = room.admit(claude);
    assert_eq!(
        writing.job.permission_mode,
        Some(RoomPermissionMode::FullAccess)
    );
}

#[test]
fn a_restart_forgets_write_requests() {
    let mut room = Room::stored();
    let claude = room.join(Provider::Claude, &["Code"]);
    let request = room.ask("fix the upload bug");
    let turn = room.admit(claude);
    room.request_write(&turn);
    room.succeed(&turn);

    room.restart();

    assert!(room.pending(claude, request));
    let again = room.admit(claude);
    assert_reads_first(&again);
    room.request_write(&again);
}

#[test]
fn a_hub_stop_after_a_write_request_keeps_the_request() {
    // How far the turn got after `hub_request_write` when the Hub stopped. Each step includes
    // the ones before it.
    let steps = ["request", "read", "interim post", "settle", "reply"];
    for (step, name) in steps.into_iter().enumerate() {
        for read_before in [true, false] {
            let case = format!("{name}, read before: {read_before}");
            let mut room = Room::stored();
            let claude = room.join(Provider::Claude, &["Code"]);
            let mut requests = vec![room.ask("fix the upload bug")];
            let turn = room.admit(claude);
            if read_before {
                room.hub.read(&turn.job.key).unwrap();
            }
            room.request_write(&turn);
            if step >= 1 {
                requests.push(room.ask("and the download bug"));
                room.hub.read(&turn.job.key).unwrap();
            }
            if step >= 2 {
                room.hub
                    .post_agent(&turn.job.key, "I need write access.", None)
                    .unwrap();
            }
            if step >= 3 {
                settle_turn_inbox(
                    &room.hub,
                    &turn.job,
                    &turn.start,
                    turn.started,
                    &turn.cancel,
                    true,
                );
            }
            if step >= 4 {
                room.hub
                    .post_reply_since(claude, turn.started, false, &turn.start, "I will fix it.")
                    .unwrap();
            }

            room.restart();

            for request in requests {
                assert!(room.pending(claude, request), "{case}: #{request}");
            }
            assert_eq!(room.events("was interrupted"), 0, "{case}");
        }
    }
}

#[test]
fn a_hub_stop_after_a_failed_read_profile_keeps_the_request() {
    let mut room = Room::stored();
    let claude = room.join(Provider::Claude, &["Code"]);
    let request = room.ask("fix the upload bug");
    let turn = room.admit(claude);
    assert!(room.hub.write_instead_of_reading_first(claude));
    settle_turn_inbox(
        &room.hub,
        &turn.job,
        &turn.start,
        turn.started,
        &turn.cancel,
        true,
    );

    room.restart();

    assert!(room.pending(claude, request));
}

#[test]
fn a_user_request_on_a_planning_task_can_write() {
    for waiting_on in [Some("user"), None] {
        let (room, claude) = Room::with_member(&["Planning"]);
        let task = room.running_task(claude, waiting_on);
        let request = room.ask("make that change now");
        let turn = room.admit(claude);
        assert_eq!(turn.start.exec_task_id, Some(task));
        assert_eq!(turn.job.turn_access, Some(TurnAccess::Read));
        assert!(turn.job.can_request_write);
        room.hub.read(&turn.job.key).unwrap();
        room.request_write(&turn);

        room.succeed(&turn);

        assert!(room.pending(claude, request), "{waiting_on:?}");
        let state: (String, Option<String>) = room
            .hub
            .conn()
            .query_row(
                "SELECT status, waiting_on FROM tasks WHERE id = ?1",
                [task],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(state, ("running".into(), waiting_on.map(str::to_owned)));
        assert_eq!(room.events("Report task #"), 0, "{waiting_on:?}");
        assert!(room.try_admit(claude, room.writer()).is_none());
        let writing = room.admit(claude);
        assert_writes(&writing);
        assert_eq!(writing.start.exec_task_id, Some(task), "{waiting_on:?}");
        assert!(room.hub.label_writer(&room.hub.conn(), claude).unwrap());
    }
}

#[tokio::test]
async fn a_turn_that_can_request_write_is_told_so() {
    let (room, claude) = Room::with_member(&["Code"]);
    room.ask("fix the upload bug");
    // A new member gets the full briefing, which holds the access line.
    let turn = room.admit(claude);

    let prompt = crate::agents::prompt(&turn.job);
    assert!(
        prompt.contains("This turn is read-only, because a chat turn starts that way"),
        "{prompt}"
    );
    assert!(
        prompt.contains("call hub_request_write(member_key, reason)"),
        "{prompt}"
    );
    assert!(!prompt.contains("to the Master.\n"), "{prompt}");
    assert!(prompt.contains("call hub_skill_edit"), "{prompt}");
    let briefing = room.hub.read(&turn.job.key).unwrap();
    assert!(
        briefing.contains("which starts read-only") && briefing.contains("hub_request_write"),
        "{briefing}"
    );
    // A tool that waits for the user needs the tokens of a running turn.
    crate::lock_or_recover(&room.hub.agent_runs, "agent_runs").insert(claude, turn.cancel.clone());
    crate::lock_or_recover(&room.hub.turn_exits, "turn_exits")
        .insert(claude, CancellationToken::new());
    let refusal = room
        .hub
        .run_skill_script(&turn.job.key, 1, "build.sh")
        .await
        .unwrap_err()
        .to_string();
    assert!(refusal.contains("hub_request_write"), "{refusal}");
    room.request_write(&turn);
    room.succeed(&turn);

    let writing = room.admit(claude);
    let prompt = crate::agents::prompt(&writing.job);
    assert!(!prompt.contains("hub_request_write"), "{prompt}");
}

#[test]
fn write_access_logs_ids_without_message_text() {
    crate::keep_debug_callsites_enabled();
    let (room, claude) = Room::with_member(&["Code"]);
    room.ask(PRIVATE_REQUEST);
    let capture = tempfile::NamedTempFile::new().unwrap();
    let subscriber = tracing_subscriber::fmt()
        .with_ansi(false)
        .with_max_level(tracing::Level::DEBUG)
        .with_writer(capture.reopen().unwrap())
        .finish();

    tracing::subscriber::with_default(subscriber, || {
        let turn = room.admit(claude);
        room.hub
            .request_write(&turn.job.key, "private reason")
            .unwrap();
        room.succeed(&turn);
        room.admit(claude);
    });

    let log = std::fs::read_to_string(capture.path()).unwrap();
    for event in [
        "Chat turn starts read-only",
        "Agent turn requested write access",
        "Turn writes for a write request",
    ] {
        let line = log
            .lines()
            .find(|line| line.contains(event))
            .unwrap_or_else(|| panic!("no {event:?} in {log}"));
        assert!(
            line.contains(&format!("room={}", room.room.id))
                && line.contains(&format!("member={claude}")),
            "{line}"
        );
    }
    assert!(!log.contains("private"), "{log}");
}
