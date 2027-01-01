//! Apply now stops a write turn and continues it in the room's current permission mode.

use super::write_request::{Room, Turn, assert_writes};
use super::*;
use crate::tasks::TaskSpec;

const NOTICE: &str = "Turn stopped to apply a new permission mode.";
const FULL: Option<RoomPermissionMode> = Some(RoomPermissionMode::FullAccess);
const AUTO: Option<RoomPermissionMode> = Some(RoomPermissionMode::Auto);

/// A room in Auto with one Claude member, its Master, that writes code.
fn auto_room() -> (Room, i64) {
    let (room, claude) = Room::with_member(&["Code", "Planning"]);
    room.hub
        .set_room_permission_mode(&room.room.code, RoomPermissionMode::Auto)
        .unwrap();
    (room, claude)
}

impl Room {
    /// Admit the turn and register its cancel token, as `start_turn` does.
    fn run(&self, member: i64) -> Turn {
        let turn = self.admit(member);
        crate::lock_or_recover(&self.hub.agent_runs, "agent_runs")
            .insert(member, turn.cancel.clone());
        turn
    }

    /// A running write turn for a chat request that the agent has read.
    fn write_turn(&self, member: i64) -> (i64, Turn) {
        let request = self
            .hub
            .post_user_to_write(&self.room.code, "fix the upload bug")
            .unwrap();
        let turn = self.run(member);
        assert_writes(&turn);
        self.hub.read(&turn.job.key).unwrap();
        (request, turn)
    }

    /// A running turn that executes a new task, which the agent has read.
    fn task_turn(&self, member: i64, label: &str) -> (i64, Turn) {
        self.assign(member, label);
        let turn = self.run(member);
        self.hub.read(&turn.job.key).unwrap();
        (turn.start.exec_task_id.expect("the task runs"), turn)
    }

    fn assign(&self, member: i64, label: &str) {
        let task = TaskSpec {
            ref_id: None,
            label: label.into(),
            provider: Some("claude".into()),
            title: "Fix the upload".into(),
            brief: None,
            after: None,
        };
        self.hub.create_tasks(&self.key(member), &[task]).unwrap();
        self.hub.dispatch_for_test(&self.room.code);
    }

    fn grant(&self) {
        self.hub.grant_full_access(&self.room.code).unwrap();
    }

    fn apply(&self) -> bool {
        self.hub
            .apply_permission_mode(&self.room.code, true)
            .unwrap()
    }

    fn detail(&self, field: &str) -> serde_json::Value {
        self.hub.room_detail(&self.room.code).unwrap()[field].clone()
    }

    fn outdated(&self) -> Option<i64> {
        self.detail("outdated_mode_member_id").as_i64()
    }

    fn stored_mode(&self) -> Option<RoomPermissionMode> {
        self.hub.room_info(&self.room.code).unwrap().permission_mode
    }

    fn cancelled(&self, turn: &Turn) {
        self.finish(turn, Err(anyhow::anyhow!("Cancelled")));
    }

    fn has_work(&self, member: i64) -> bool {
        self.hub
            .agents_with_work_after(0)
            .unwrap()
            .contains(&member)
    }

    fn task(&self, id: i64) -> (String, Option<String>) {
        self.hub
            .conn()
            .query_row(
                "SELECT status, waiting_on FROM tasks WHERE id = ?1",
                [id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap()
    }

    fn report(&self, member: i64, task: i64, state: &str, waiting_on: Option<&str>) {
        self.hub
            .update_task(&self.key(member), task, state, waiting_on, None)
            .unwrap();
    }
}

#[test]
fn apply_now_continues_a_chat_turn_with_full_access() {
    let (room, claude) = auto_room();
    let (request, turn) = room.write_turn(claude);
    assert_eq!(room.outdated(), None);
    room.grant();
    assert_eq!(room.outdated(), Some(claude));
    assert_eq!(room.detail("outdated_mode"), "auto");
    assert_eq!(room.detail("full_access_turn"), false);
    assert!(!turn.cancel.is_cancelled());

    assert!(room.apply());
    assert!(turn.cancel.is_cancelled());
    assert_eq!(room.outdated(), None);
    room.cancelled(&turn);

    assert!(room.pending(claude, request));
    assert_eq!(room.events(NOTICE), 1);
    assert_eq!(room.events("Claude continues in the same session"), 1);
    let next = room.run(claude);
    assert_writes(&next);
    assert_eq!(next.job.permission_mode, FULL);
    assert_eq!(next.job.session, turn.job.session);
    assert!(next.start.wakes.contains(&request));
    assert_eq!(room.stored_mode(), AUTO);
}

#[test]
fn apply_now_continues_a_task_turn() {
    let (room, claude) = auto_room();
    let (task, turn) = room.task_turn(claude, "Code");
    room.grant();
    assert!(room.apply());
    room.cancelled(&turn);

    assert_eq!(room.task(task).0, "queued");
    assert_eq!(room.events(NOTICE), 0);
    assert_eq!(room.events("Resuming task"), 1);
    assert_eq!(room.events(crate::agents::CHECK_LAST_ACTION), 1);
    let next = room.run(claude);
    assert_eq!(next.start.exec_task_id, Some(task));
    assert_eq!(next.job.permission_mode, FULL);
    assert_eq!(next.start.wakes.len(), 1);
}

#[test]
fn apply_now_keeps_write_access_without_a_user_message() {
    let (room, claude) = auto_room();
    room.hub_event(claude, "Granted permission for `npm test`.");
    let turn = room.run(claude);
    assert_writes(&turn);
    room.hub.read(&turn.job.key).unwrap();
    room.grant();
    assert!(room.apply());
    room.cancelled(&turn);

    let next = room.run(claude);
    assert!(!next.start.woken_by_grant && !next.start.woken_by_user);
    assert_writes(&next);
    assert_eq!(next.job.permission_mode, FULL);
}

#[test]
fn choosing_auto_continues_the_full_access_turn() {
    let (room, claude) = auto_room();
    room.grant();
    let (request, turn) = room.write_turn(claude);
    assert_eq!(turn.job.permission_mode, FULL);
    assert_eq!(room.detail("full_access_turn"), true);

    room.hub.continue_in_auto(&room.room.code).unwrap();
    assert!(turn.cancel.is_cancelled());
    room.cancelled(&turn);

    assert_eq!(room.events("Full access was revoked"), 0);
    assert_eq!(room.events(NOTICE), 1);
    let next = room.run(claude);
    assert_writes(&next);
    assert_eq!(next.job.permission_mode, AUTO);
    assert!(next.start.wakes.contains(&request));
}

#[test]
fn apply_now_leaves_read_and_current_turns_alone() {
    let (room, claude) = auto_room();
    assert!(!room.apply());
    room.ask("how does the upload work?");
    let read = room.run(claude);
    assert!(!read.job.can_write);
    room.grant();
    assert_eq!(room.outdated(), None);
    assert!(!room.apply());
    assert!(!read.cancel.is_cancelled());
    room.succeed(&read);

    let (_, write) = room.write_turn(claude);
    assert!(!room.apply());
    assert!(!write.cancel.is_cancelled());
    assert_eq!(room.events(NOTICE), 0);
}

#[test]
fn a_second_apply_changes_nothing() {
    let (room, claude) = auto_room();
    let (_, turn) = room.write_turn(claude);
    room.grant();
    assert!(room.apply());
    assert!(!room.apply());
    room.cancelled(&turn);
    assert!(!room.apply());
    assert_eq!(room.events(NOTICE), 1);
}

#[test]
fn apply_now_does_not_restart_a_settling_turn() {
    let (room, claude) = auto_room();
    let (request, turn) = room.write_turn(claude);
    room.grant();
    room.hub.begin_settling(&turn.job);
    assert_eq!(room.outdated(), None);
    assert!(!room.apply());
    room.succeed(&turn);

    assert!(!turn.cancel.is_cancelled());
    assert!(!room.pending(claude, request));
    assert!(!room.has_work(claude));
}

#[test]
fn ending_the_grant_keeps_a_settling_reply() {
    for end_grant in [
        |room: &Room| room.hub.continue_in_auto(&room.room.code),
        |room: &Room| room.hub.clear_full_access(&room.room.code).map(drop),
    ] {
        let (room, claude) = auto_room();
        room.grant();
        let (_, turn) = room.write_turn(claude);
        room.hub.begin_settling(&turn.job);
        end_grant(&room).unwrap();
        room.succeed(&turn);

        assert!(!turn.cancel.is_cancelled());
        let messages = room.hub.messages(&room.room.code, 0).unwrap();
        assert!(messages.iter().any(|m| m.body == "I will fix it."));
        assert_eq!(room.events("Full access was revoked"), 0);
        assert_eq!(room.events(NOTICE), 0);
        assert!(!room.has_work(claude));
    }
}

#[test]
fn choosing_auto_always_ends_the_grant() {
    for write in [false, true] {
        let (room, claude) = auto_room();
        let turn = if write {
            room.write_turn(claude).1
        } else {
            room.ask("how does the upload work?");
            room.run(claude)
        };
        room.grant();
        room.hub.continue_in_auto(&room.room.code).unwrap();

        assert!(!turn.cancel.is_cancelled(), "write: {write}");
        let detail = room.hub.room_detail(&room.room.code).unwrap();
        assert_eq!(detail["full_access_session"], false);
        assert_eq!(room.stored_mode(), AUTO);
    }
}

#[test]
fn a_reply_after_apply_now_is_discarded() {
    let (room, claude) = auto_room();
    let (request, turn) = room.write_turn(claude);
    room.grant();
    assert!(room.apply());
    room.succeed(&turn);

    let messages = room.hub.messages(&room.room.code, 0).unwrap();
    assert!(!messages.iter().any(|m| m.body == "I will fix it."));
    assert!(room.pending(claude, request));
    assert_eq!(room.events(NOTICE), 1);
}

#[test]
fn a_failure_after_apply_now_is_not_reported() {
    let (room, claude) = auto_room();
    let (_, turn) = room.write_turn(claude);
    room.grant();
    assert!(room.apply());
    let result = finish_scheduled_turn(
        &room.hub,
        &turn.job,
        &turn.start,
        turn.started,
        &turn.cancel,
        i64::MAX,
        &Err(anyhow::anyhow!("API Error: 500")),
    );

    assert!(result == TurnResult::Ok);
    assert_eq!(room.events("could not run"), 0);
    assert!(room.has_work(claude));
}

#[test]
fn a_message_during_apply_now_joins_the_continued_turn() {
    let (room, claude) = auto_room();
    let (request, turn) = room.write_turn(claude);
    room.grant();
    assert!(room.apply());
    let stopping = room.ask("and add a test");
    room.cancelled(&turn);
    let stopped = room.ask("and update the docs");

    let next = room.run(claude);
    assert_writes(&next);
    for message in [request, stopping, stopped] {
        assert!(next.start.wakes.contains(&message));
    }
}

#[test]
fn resume_during_apply_now_runs_one_turn() {
    for resume_first in [true, false] {
        let (room, claude) = auto_room();
        let (_, turn) = room.write_turn(claude);
        room.grant();
        assert!(room.apply());
        if resume_first {
            room.hub.resume_agent(claude).unwrap();
        }
        room.cancelled(&turn);
        if !resume_first {
            room.hub.resume_agent(claude).unwrap();
        }

        assert_eq!(room.events(NOTICE), 1);
        let next = room.run(claude);
        assert_writes(&next);
        // The request and both notices.
        assert_eq!(next.start.wakes.len(), 3);
        room.hub.read(&next.job.key).unwrap();
        room.succeed(&next);
        assert!(!room.has_work(claude));
    }
}

#[test]
fn restart_discards_the_continue_notice() {
    for restart_first in [true, false] {
        let (room, claude) = auto_room();
        let (request, turn) = room.write_turn(claude);
        room.grant();
        assert!(room.apply());
        if restart_first {
            room.hub.restart_agent(claude).unwrap();
        }
        room.cancelled(&turn);
        if !restart_first {
            room.hub.restart_agent(claude).unwrap();
        }

        assert_eq!(room.events(NOTICE), usize::from(!restart_first));
        let next = room.run(claude);
        assert!(!next.start.woken_to_continue);
        assert_eq!(next.start.wakes, [request]);
        assert_ne!(next.job.session, turn.job.session);
    }

    // A queued task still runs after a Restart.
    let (room, claude) = auto_room();
    let (task, turn) = room.task_turn(claude, "Code");
    room.grant();
    assert!(room.apply());
    room.hub.restart_agent(claude).unwrap();
    room.cancelled(&turn);
    assert_eq!(room.run(claude).start.exec_task_id, Some(task));
}

#[test]
fn a_task_closed_by_someone_else_does_not_continue() {
    for (action, reported) in [
        ("cancel", false),
        ("done", false),
        ("cancel", true),
        ("done", true),
    ] {
        let (room, claude) = auto_room();
        let (task, turn) = room.task_turn(claude, "Code");
        if reported {
            room.report(claude, task, "waiting", Some("user"));
        }
        room.grant();
        assert!(room.apply());
        room.hub.task_action(task, action).unwrap();
        let (state, _) = room.task(task);
        room.cancelled(&turn);

        assert_eq!(room.task(task).0, state, "{action}");
        assert_eq!(room.events(NOTICE), 0, "{action}, reported: {reported}");
        assert_eq!(room.events("Resuming task"), 0, "{action}");
    }
}

#[test]
fn a_finished_task_is_not_queued_again() {
    let (room, claude) = auto_room();
    let (task, turn) = room.task_turn(claude, "Planning");
    // A task turn writes here because the user asked for it.
    crate::lock_or_recover(&room.hub.active_turns, "active_turns")
        .get_mut(&claude)
        .unwrap()
        .access = Some(crate::agents::TurnAccess::Write);
    room.report(claude, task, "done", None);
    assert_eq!(room.task(task).0, "done");
    room.grant();
    assert!(room.apply());
    room.cancelled(&turn);

    assert_eq!(room.task(task).0, "done");
    assert_eq!(room.events("Resuming task"), 0);
    assert_eq!(room.events(NOTICE), 1);
    assert!(room.has_work(claude));
}

#[test]
fn apply_now_keeps_a_reported_wait() {
    let (room, claude) = auto_room();
    let (task, turn) = room.task_turn(claude, "Code");
    room.report(claude, task, "waiting", Some("user"));
    let waiting = room.task(task);
    assert_eq!(waiting.1.as_deref(), Some("user"));
    room.grant();
    assert!(room.apply());
    room.cancelled(&turn);

    assert_eq!(room.task(task), waiting);
    assert_eq!(room.events(NOTICE), 1);
    let next = room.run(claude);
    assert_eq!(next.start.exec_task_id, None);
    assert_writes(&next);
    assert_eq!(room.task(task), waiting);
}

#[test]
fn apply_now_keeps_a_held_completion() {
    let (room, claude) = auto_room();
    let profile = crate::tasks::tests::harness_profile(serde_json::json!([{
        "id": "work", "label": "Code", "instructions": "Do work",
        "gates": [{"id": "mock-check", "params": {"mode": "user"}}]
    }]));
    room.hub
        .create_profile_tasks(&room.key(claude), &profile)
        .unwrap();
    room.hub.dispatch_for_test(&room.room.code);
    let turn = room.run(claude);
    let task = turn.start.exec_task_id.expect("the task runs");
    room.report(claude, task, "done", None);
    let held = || -> i64 {
        room.hub
            .conn()
            .query_row(
                "SELECT COUNT(*) FROM harness_completions WHERE task_id = ?1",
                [task],
                |row| row.get(0),
            )
            .unwrap()
    };
    let state = room.task(task);
    assert_eq!((held(), state.0.as_str()), (1, "running"));
    room.grant();
    assert!(room.apply());
    room.cancelled(&turn);

    assert_eq!((held(), room.task(task)), (1, state));
    assert_eq!(room.events(NOTICE), 1);
}

#[test]
fn a_task_the_master_cancels_does_not_continue() {
    let (room, claude) = auto_room();
    let codex = room.join(Provider::Codex, &["Code"]);
    let task = TaskSpec {
        ref_id: None,
        label: "Code".into(),
        provider: Some("codex".into()),
        title: "Fix the upload".into(),
        brief: None,
        after: None,
    };
    room.hub.create_tasks(&room.key(claude), &[task]).unwrap();
    room.hub.dispatch_for_test(&room.room.code);
    let turn = room.run(codex);
    let task = turn.start.exec_task_id.expect("the task runs");
    room.hub.read(&turn.job.key).unwrap();
    room.report(codex, task, "waiting", Some("user"));
    room.grant();
    assert!(room.apply());
    room.report(claude, task, "cancelled", None);
    room.cancelled(&turn);

    assert_eq!(room.task(task).0, "cancelled");
    assert_eq!(room.events(NOTICE), 0);
    assert!(!room.has_work(codex));
}

#[test]
fn a_continue_notice_does_not_widen_a_task_turn() {
    let (room, claude) = auto_room();
    let (_, turn) = room.write_turn(claude);
    room.grant();
    assert!(room.apply());
    room.assign(claude, "Planning");
    room.cancelled(&turn);

    // Without the request, only the notice could make this turn write.
    room.hub
        .conn()
        .execute(
            "UPDATE inbox SET delivered_at = unixepoch() WHERE member_id = ?1
               AND message_id IN (SELECT id FROM messages WHERE kind = 'chat')",
            [claude],
        )
        .unwrap();
    let next = room.run(claude);
    assert!(next.start.woken_to_continue && next.start.exec_task_id.is_some());
    assert!(!next.job.can_write);
    assert_eq!(next.job.permission_mode, AUTO);
}

#[test]
fn the_continued_turn_uses_the_mode_at_admission() {
    let (room, claude) = auto_room();
    let (_, turn) = room.write_turn(claude);
    room.grant();
    assert!(room.apply());
    room.cancelled(&turn);
    room.hub.clear_full_access(&room.room.code).unwrap();

    let next = room.run(claude);
    assert_writes(&next);
    assert_eq!(next.job.permission_mode, AUTO);
}

#[test]
fn the_continued_turn_waits_for_the_writer_lock() {
    let (room, claude) = auto_room();
    let (_, turn) = room.write_turn(claude);
    room.grant();
    assert!(room.apply());
    room.cancelled(&turn);

    assert!(room.try_admit(claude, room.writer()).is_none());
    assert_eq!(room.events("Claude is waiting: another agent"), 1);
    assert_writes(&room.run(claude));
}

#[test]
fn a_failed_continued_turn_follows_the_retry_rules() {
    let (room, claude) = auto_room();
    let (request, turn) = room.write_turn(claude);
    room.grant();
    assert!(room.apply());
    room.cancelled(&turn);
    let next = room.run(claude);
    room.hub.read(&next.job.key).unwrap();
    room.finish(&next, Err(anyhow::anyhow!("API Error: 500")));

    assert_eq!(room.events("could not run"), 1);
    assert_eq!(room.events(NOTICE), 1);
    assert_eq!(room.run(claude).start.wakes, [request]);
}

#[test]
fn a_handoff_discards_the_continue_notice() {
    for stopping in [true, false] {
        let (room, claude) = auto_room();
        let (request, turn) = room.write_turn(claude);
        room.grant();
        assert!(room.apply());
        if !stopping {
            room.cancelled(&turn);
        }
        let codex = room.join(Provider::Codex, &["Planning"]);
        room.hub
            .conn()
            .execute(
                "UPDATE members SET exhausted_until = unixepoch() + 9000 WHERE id = ?1",
                [claude],
            )
            .unwrap();
        room.hub.check_exhausted_masters().unwrap();
        if stopping {
            room.cancelled(&turn);
        }

        assert!(room.pending(codex, request), "stopping: {stopping}");
        assert!(!room.pending(claude, request), "stopping: {stopping}");
        assert!(!room.has_work(claude), "stopping: {stopping}");
    }
}

#[test]
fn a_removed_member_does_not_continue() {
    let (room, claude) = auto_room();
    let (_, turn) = room.write_turn(claude);
    room.grant();
    assert!(room.apply());
    room.hub.remove_member(claude).unwrap();
    room.cancelled(&turn);

    assert_eq!(room.events(NOTICE), 0);
    assert!(!room.has_work(claude));
    let detail = room.hub.room_detail(&room.room.code).unwrap();
    assert_eq!(detail["full_access_session"], false);
}

#[test]
fn label_changes_do_not_remove_the_continued_access() {
    let (room, claude) = auto_room();
    let (_, turn) = room.write_turn(claude);
    room.grant();
    assert!(room.apply());
    room.cancelled(&turn);
    room.hub.set_test_labels(claude, &["Planning"]).unwrap();
    assert_writes(&room.run(claude));
}

/// A room on a database file, in Auto, with a write turn that Apply now just stopped.
fn stored_restart() -> (Room, i64, Turn) {
    let room = Room::stored();
    let claude = room.join(Provider::Claude, &["Code"]);
    room.hub
        .set_room_permission_mode(&room.room.code, RoomPermissionMode::Auto)
        .unwrap();
    let (_, turn) = room.write_turn(claude);
    room.grant();
    assert!(room.apply());
    (room, claude, turn)
}

#[test]
fn a_hub_stop_during_apply_now_recovers_the_turn() {
    let (mut room, claude, _turn) = stored_restart();
    room.restart();

    assert_eq!(room.events(NOTICE), 0);
    assert_eq!(room.events("was interrupted by a Hub restart"), 1);
    assert_eq!(room.outdated(), None);
    assert!(!room.has_work(claude));
}

#[test]
fn a_continue_notice_survives_a_hub_restart() {
    let (mut room, claude, turn) = stored_restart();
    room.cancelled(&turn);
    room.restart();

    let next = room.run(claude);
    assert!(next.start.woken_to_continue);
    assert_writes(&next);
    assert_eq!(next.job.permission_mode, AUTO);
}

#[test]
fn apply_now_without_a_session_says_so() {
    let dir = tempfile::tempdir().unwrap();
    let hub = hub();
    let room = Room {
        room: legacy_room(&hub, dir.path()),
        hub,
        dir,
    };
    let agy = room.join(Provider::Antigravity, &["Code"]);
    let (_, turn) = room.write_turn(agy);
    assert_eq!(turn.job.session, None);
    room.grant();
    assert!(room.apply());
    room.cancelled(&turn);
    assert_eq!(
        room.events("continues in a new session, because none was saved yet."),
        1
    );
}

#[test]
fn apply_now_stops_hub_side_work() {
    let (room, claude) = auto_room();
    let (_, _turn) = room.write_turn(claude);
    // Reviewed commands, skill scripts and MCP calls wait on this token.
    crate::lock_or_recover(&room.hub.turn_exits, "turn_exits")
        .insert(claude, CancellationToken::new());
    let (cancelled, _) = room.hub.turn_tokens(claude).unwrap();
    room.grant();
    assert!(room.apply());
    assert!(cancelled.is_cancelled());
}

#[test]
fn a_legacy_turn_is_outdated_after_choosing_auto() {
    let (room, claude) = Room::with_member(&["Code"]);
    let (_, turn) = room.write_turn(claude);
    assert_eq!(turn.job.permission_mode, None);
    assert_eq!(room.outdated(), None);
    room.hub.continue_in_auto(&room.room.code).unwrap();
    assert!(!turn.cancel.is_cancelled());
    assert_eq!(room.outdated(), Some(claude));
    assert!(room.detail("outdated_mode").is_null());
    assert!(room.apply());
    room.cancelled(&turn);
    assert_eq!(room.run(claude).job.permission_mode, AUTO);
}

#[test]
fn a_folder_move_before_the_continued_turn_starts_a_new_session() {
    let (room, claude) = auto_room();
    let (_, turn) = room.write_turn(claude);
    room.grant();
    assert!(room.apply());
    room.cancelled(&turn);
    {
        let conn = room.hub.conn();
        let (project, folder): (i64, String) = conn
            .query_row(
                "SELECT r.project_id, m.folder FROM members m JOIN rooms r ON r.id = m.room_id
                 WHERE m.id = ?1",
                [claude],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        let moved = room.dir.path().join("moved");
        std::fs::create_dir(&moved).unwrap();
        crate::agents::move_project_agents(&conn, project, &folder, moved.to_str().unwrap())
            .unwrap();
    }
    let next = room.run(claude);
    assert_writes(&next);
    assert_ne!(next.job.session, turn.job.session);
}

#[test]
fn apply_now_to_full_access_needs_the_owner_key() {
    let (room, claude) = auto_room();
    let (_, turn) = room.write_turn(claude);
    room.grant();
    let error = room
        .hub
        .apply_permission_mode(&room.room.code, false)
        .unwrap_err();
    assert!(error.to_string().contains("desktop app"), "{error}");
    assert!(!turn.cancel.is_cancelled());
    assert_eq!(room.outdated(), Some(claude));
}

/// Ask for `npm test` in the running turn, apply the mode while the card is open, and return the
/// card's status after the turn.
async fn card_after_apply_now(room: &Room, claude: i64) -> String {
    let (_, turn) = room.write_turn(claude);
    let key = turn.job.key.clone();
    let input = serde_json::json!({"command": "npm test"});
    let ask = room
        .hub
        .ask_permission_in_turn(&key, "Bash", &input, Duration::from_secs(30));
    let card = || {
        let cards = room.hub.permission_requests(&room.room.code).unwrap();
        cards.first().map(|card| card.status.clone())
    };
    let apply = async {
        while card().is_none() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        room.grant();
        assert!(room.apply());
    };
    tokio::pin!(ask);
    // The provider process ends with the turn, and its call with it.
    tokio::select! {
        biased;
        _ = &mut ask => panic!("The card was decided"),
        () = apply => {}
    }
    room.hub.drop_prompt_waits(claude);
    assert!(ask.await.is_ok());
    room.cancelled(&turn);
    card().unwrap()
}

#[tokio::test]
async fn apply_now_keeps_a_legacy_card() {
    let (room, claude) = Room::with_member(&["Code"]);
    assert_eq!(card_after_apply_now(&room, claude).await, "pending");
    assert_writes(&room.run(claude));
}

#[tokio::test]
async fn apply_now_expires_the_open_card() {
    let (room, claude) = auto_room();
    assert_eq!(card_after_apply_now(&room, claude).await, "expired");
}

/// The real agent loop, with a provider process that only ends when it is stopped.
#[cfg(unix)]
#[tokio::test]
async fn the_agent_loop_continues_the_stopped_turn_in_the_new_mode() {
    let (room, claude) = Room::with_member(&["Code"]);
    // Without a session ID, Strix does not look for transcripts in the real home folder.
    room.hub
        .conn()
        .execute("UPDATE members SET cli_session_id = NULL", [])
        .unwrap();
    let dir = room.dir.path();
    let engine = AgentEngine {
        claude: Some(fake_cli(
            dir,
            "claude",
            r#"cat > /dev/null
if [ -f "$d/first" ]; then
  if kill -0 "$(cat "$d/first")" 2>/dev/null; then touch "$d/overlap"; fi
  echo "$@" > "$d/second"
  echo '{"is_error":false,"result":"Continued."}'
else
  echo "$@" > "$d/first-args"; echo $$ > "$d/first.tmp"; mv "$d/first.tmp" "$d/first"
  exec sleep 60
fi"#,
        )),
        ..engine(dir)
    };
    let ct = CancellationToken::new();
    tokio::spawn(agent_loop(room.hub.clone(), engine, ct.clone()));
    room.hub
        .post_user_to_write(&room.room.code, "fix the upload bug")
        .unwrap();
    wait_for("the first turn", || dir.join("first").exists()).await;
    room.grant();
    assert_eq!(room.outdated(), Some(claude));

    assert!(room.apply());
    let replied = || {
        let messages = room.hub.messages(&room.room.code, 0).unwrap();
        messages.iter().any(|m| m.body == "Continued.")
    };
    wait_for("the continued turn", replied).await;
    wait_for("the end of the work", || !room.has_work(claude)).await;
    ct.cancel();

    let args = |file: &str| std::fs::read_to_string(dir.join(file)).unwrap();
    assert!(args("first-args").contains("--permission-mode acceptEdits"));
    assert!(args("second").contains("--permission-mode auto"));
    assert!(!dir.join("overlap").exists(), "The old process still ran");
    assert_eq!(room.events(NOTICE), 1);
}
