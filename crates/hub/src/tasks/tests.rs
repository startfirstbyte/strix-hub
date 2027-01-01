use crate::hub::MessageKind;
use std::time::Instant;

use rusqlite::{OptionalExtension, params};

use super::dispatch::dispatch_ready_tasks_for;
use super::settlement::{TaskTurnDecision, TaskTurnInput, ask_waiting_on, decide_task_turn};
use super::*;
use crate::{
    db,
    hub::{Hub, NewRoomProvider, TurnStart, insert_message},
    permissions::{REQUEST_TTL_SECS, has_pending_for_task},
    text,
};

mod question;

fn hub() -> Hub {
    Hub::new(db::open_in_memory().unwrap())
}

/// Default input: no stops, no errors, no waiting for permissions, no updates to the MCP, no answers.
fn input<'a>(reply: Option<&'a str>) -> TaskTurnInput<'a> {
    TaskTurnInput {
        stopped: false,
        revoked: false,
        mode_restart: false,
        error: None,
        has_pending_permission: false,
        mcp_updated_this_task: false,
        woken_by_user: false,
        reminded: false,
        claude_denied: false,
        reply,
    }
}

#[test]
fn decide_stopped_beats_everything() {
    let i = TaskTurnInput {
        stopped: true,
        error: Some("failed"),
        has_pending_permission: true,
        mcp_updated_this_task: true,
        ..input(Some("DONE"))
    };
    assert_eq!(decide_task_turn(&i), TaskTurnDecision::Requeue);
}

#[test]
fn decide_revoked_waits_for_the_user_unless_the_agent_set_the_state() {
    let mut i = TaskTurnInput {
        stopped: true,
        revoked: true,
        ..input(Some("DONE"))
    };
    assert!(matches!(
        decide_task_turn(&i),
        TaskTurnDecision::AwaitUser { .. }
    ));
    i.mcp_updated_this_task = true;
    assert_eq!(decide_task_turn(&i), TaskTurnDecision::KeepTaskState);
}

#[test]
fn decide_error_beats_pending_mcp_and_reply() {
    let i = TaskTurnInput {
        error: Some("timed out\ndetails"),
        has_pending_permission: true,
        mcp_updated_this_task: true,
        ..input(Some("DONE"))
    };
    assert_eq!(
        decide_task_turn(&i),
        TaskTurnDecision::Fail {
            note: "timed out details".into()
        }
    );
    // There are no letters: default note.
    let blank = TaskTurnInput {
        error: Some("  "),
        ..input(None)
    };
    assert_eq!(
        decide_task_turn(&blank),
        TaskTurnDecision::Fail {
            note: "Agent turn failed".into()
        }
    );
}

#[test]
fn decide_pending_permission_beats_mcp_update_and_reply() {
    let i = TaskTurnInput {
        has_pending_permission: true,
        mcp_updated_this_task: true,
        ..input(Some("DONE"))
    };
    assert_eq!(
        decide_task_turn(&i),
        TaskTurnDecision::KeepRunningPendingPermission
    );
}

#[test]
fn decide_mcp_update_beats_reply() {
    for reply in [
        Some("DONE by mistake"),
        Some("ASK what now?"),
        Some("BLOCKED"),
        Some(" "),
        None,
    ] {
        let i = TaskTurnInput {
            mcp_updated_this_task: true,
            ..input(reply)
        };
        assert_eq!(decide_task_turn(&i), TaskTurnDecision::KeepTaskState);
    }
}

#[test]
fn decide_reply_branches() {
    assert_eq!(
        decide_task_turn(&input(Some("ASK which color should I use?"))),
        TaskTurnDecision::Ask {
            note: Some("ASK which color should I use?".into())
        }
    );
    assert_eq!(
        decide_task_turn(&input(Some("**BLOCKED** API is missing"))),
        TaskTurnDecision::Blocked {
            note: Some("**BLOCKED** API is missing".into())
        }
    );
    assert_eq!(
        decide_task_turn(&input(Some("DONE finished"))),
        TaskTurnDecision::Done {
            note: Some("DONE finished".into())
        }
    );
    // The keyword only counts when standing alone: "ASKING" is the usual answer.
    assert!(matches!(
        decide_task_turn(&input(Some("ASKING again later"))),
        TaskTurnDecision::Done { .. }
    ));
    // Empty or blank or no answer -> failed.
    let empty = TaskTurnDecision::Fail {
        note: "Empty response".into(),
    };
    assert_eq!(decide_task_turn(&input(None)), empty);
    assert_eq!(decide_task_turn(&input(Some(""))), empty);
    assert_eq!(decide_task_turn(&input(Some("  \n "))), empty);
}

#[test]
fn update_state_rejects_invalid_input_with_the_original_messages() {
    let state_error = "State must be done, waiting, blocked, or cancelled";
    let waiting_error = "The waiting state requires waiting_on to be user or provider";
    for bad in ["", "queued", "Done", "running"] {
        assert_eq!(
            UpdateState::parse(bad, None).unwrap_err().to_string(),
            state_error
        );
    }
    for waiting_on in [None, Some(""), Some("nobody"), Some("User")] {
        assert_eq!(
            UpdateState::parse("waiting", waiting_on)
                .unwrap_err()
                .to_string(),
            waiting_error
        );
    }
    assert_eq!(
        UpdateState::parse("waiting", Some(" provider ")).unwrap(),
        UpdateState::Waiting(WaitingOn::Provider)
    );
    // `waiting_on` is ignored for every other state.
    assert_eq!(
        UpdateState::parse("done", Some("nobody")).unwrap(),
        UpdateState::Done
    );
}

#[test]
fn update_task_surfaces_invalid_state_errors_before_touching_the_task() {
    let h = hub();
    let (_code, _, _, _, ak) = setup_room(&h);
    assert_eq!(
        h.update_task(&ak, 1, "queued", None, None)
            .unwrap_err()
            .to_string(),
        "State must be done, waiting, blocked, or cancelled"
    );
    assert_eq!(
        h.update_task(&ak, 1, "waiting", Some("nobody"), None)
            .unwrap_err()
            .to_string(),
        "The waiting state requires waiting_on to be user or provider"
    );
}

#[test]
fn ask_waiting_on_follows_mentions() {
    assert_eq!(ask_waiting_on(true), WaitingOn::Provider);
    assert_eq!(ask_waiting_on(false), WaitingOn::User);
}

fn label_id(h: &Hub, name: &str) -> i64 {
    h.list_labels()
        .unwrap()
        .into_iter()
        .find(|l| l.name == name)
        .unwrap()
        .id
}

fn member_key(h: &Hub, id: i64) -> String {
    h.conn()
        .query_row("SELECT session_key FROM members WHERE id = ?1", [id], |r| {
            r.get(0)
        })
        .unwrap()
}

fn setup_room(h: &Hub) -> (String, i64, String, i64, String) {
    setup_room_with_worker(h, "antigravity")
}

#[test]
fn status_change_logs_task_actor_and_event_without_notes() {
    crate::keep_debug_callsites_enabled();
    let h = hub();
    let (code, _, master_key, _, worker_key) = setup_room(&h);
    h.create_tasks(
        &master_key,
        &[spec(None, "Design", "Private task title", None)],
    )
    .unwrap();
    let task = h.room_tasks(&code).unwrap()[0].tasks[0].id;

    let capture = tempfile::NamedTempFile::new().unwrap();
    let subscriber = tracing_subscriber::fmt()
        .with_ansi(false)
        .with_max_level(tracing::Level::DEBUG)
        .with_writer(capture.reopen().unwrap())
        .finish();
    tracing::subscriber::with_default(subscriber, || {
        h.update_task(
            &worker_key,
            task,
            "blocked",
            None,
            Some("Private block note"),
        )
        .unwrap();
    });
    let log = std::fs::read_to_string(capture.path()).unwrap();
    let line = log
        .lines()
        .find(|line| line.contains("Task status changed"))
        .unwrap_or_else(|| panic!("status change log missing from {log:?}"));
    for field in [
        "DEBUG".into(),
        format!("task={task}"),
        "actor=Agent".into(),
        "event=\"block\"".into(),
        "to=\"blocked\"".into(),
        "rows=1".into(),
    ] {
        assert!(line.contains(&field), "missing {field} in {line}");
    }
    assert!(!log.contains("Private block note"));
    assert!(!log.contains("Private task title"));
}

#[test]
fn dispatch_write_failure_logs_room_member_and_task() {
    let h = hub();
    let (code, _, master_key, worker, _) = setup_room(&h);
    h.create_tasks(
        &master_key,
        &[spec(None, "Design", "Private task title", None)],
    )
    .unwrap();
    let room = h.room_info(&code).unwrap().id;
    let task = h.room_tasks(&code).unwrap()[0].tasks[0].id;
    let conn = h.conn();
    conn.execute_batch(
        "CREATE TEMP TRIGGER reject_dispatch BEFORE UPDATE OF status ON tasks
         WHEN NEW.status = 'queued'
         BEGIN SELECT RAISE(ABORT, 'simulated dispatch failure'); END;",
    )
    .unwrap();

    let capture = tempfile::NamedTempFile::new().unwrap();
    let subscriber = tracing_subscriber::fmt()
        .with_ansi(false)
        .with_max_level(tracing::Level::WARN)
        .with_writer(capture.reopen().unwrap())
        .finish();
    let error = tracing::subscriber::with_default(subscriber, || {
        dispatch_ready_tasks_for(&conn, room, None).unwrap_err()
    });
    assert_eq!(error.to_string(), "simulated dispatch failure");
    let log = std::fs::read_to_string(capture.path()).unwrap();
    let warning = log
        .lines()
        .find(|line| line.contains("Could not dispatch task"))
        .expect("dispatch warning");
    for field in [
        "WARN".into(),
        format!("room={room}"),
        format!("member={worker}"),
        format!("task={task}"),
    ] {
        assert!(warning.contains(&field), "missing {field} in {warning}");
    }
    assert!(!log.contains("Private task title"));
}

fn setup_room_with_worker(h: &Hub, provider: &str) -> (String, i64, String, i64, String) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().to_string_lossy().into_owned();
    // Keep the path existing in the DB: Temporary directory needed only to create space.
    let room = h
        .create_labels_room(
            &path,
            &[
                NewRoomProvider {
                    provider: "claude".into(),
                    master: true,
                    label_ids: vec![
                        label_id(h, "Planning"),
                        label_id(h, "Code"),
                        label_id(h, "Testing"),
                    ],
                    model: None,
                    effort: None,
                },
                NewRoomProvider {
                    provider: provider.into(),
                    master: false,
                    label_ids: vec![label_id(h, "Design"), label_id(h, "Design review")],
                    model: None,
                    effort: None,
                },
            ],
        )
        .unwrap();
    let ms = h.members(&room.code).unwrap();
    let claude = ms.iter().find(|m| m.label == "Claude").unwrap().id;
    let worker = ms.iter().find(|m| !m.master).unwrap().id;
    let ck = member_key(h, claude);
    let wk = member_key(h, worker);
    h.read(&ck).unwrap();
    h.read(&wk).unwrap();
    (room.code, claude, ck, worker, wk)
}

fn spec(ref_id: Option<&str>, label: &str, title: &str, after: Option<Vec<&str>>) -> TaskSpec {
    TaskSpec {
        ref_id: ref_id.map(str::to_string),
        label: label.to_string(),
        provider: None,
        title: title.to_string(),
        brief: Some(format!("Details for {title}")),
        after: after.map(|a| a.into_iter().map(str::to_string).collect()),
    }
}

fn assigned_worker(h: &Hub, label: &str) -> (String, i64, i64, String) {
    let (room, master, key, worker, wk) = setup_room_with_worker(h, "codex");
    if label == "Code" {
        h.update_member_labels(worker, &[label_id(h, "Code")], None, None)
            .unwrap();
    }
    let mut task = spec(None, label, "Work", None);
    task.provider = Some("codex".into());
    h.create_tasks(&key, &[task]).unwrap();
    h.dispatch_for_test(&room);
    (room, master, worker, wk)
}

fn stage_history(h: &Hub, task: i64) -> Vec<(String, Option<String>)> {
    let conn = h.conn();
    let rows: Vec<(String, Option<String>, i64)> = conn
        .prepare("SELECT stage, reason, at FROM task_stage_history WHERE task_id = ? ORDER BY id")
        .unwrap()
        .query_map([task], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert!(rows.iter().all(|r| r.2 > 0));
    assert!(rows.windows(2).all(|pair| pair[0].2 <= pair[1].2));
    rows.into_iter()
        .map(|(stage, reason, _)| (stage, reason))
        .collect()
}

fn assert_stages(h: &Hub, task: i64, expected: &[(&str, Option<&str>)]) {
    let history = stage_history(h, task);
    let actual: Vec<_> = history
        .iter()
        .map(|(stage, reason)| (stage.as_str(), reason.as_deref()))
        .collect();
    assert_eq!(actual, expected);
}

#[test]
fn task_dispatch_observes_dependency_then_busy_provider_once_per_change() {
    let h = hub();
    let (room, _, master, _, worker) = setup_room(&h);
    h.create_tasks(
        &master,
        &[
            spec(Some("first"), "Design", "First", None),
            spec(None, "Design", "Already ready", None),
            spec(None, "Design", "Dependent", Some(vec!["first"])),
        ],
    )
    .unwrap();

    h.dispatch_for_test(&room);
    h.dispatch_for_test(&room);
    assert_stages(&h, 2, &[("plan", None), ("wait", Some("provider_busy"))]);
    assert_stages(&h, 3, &[("plan", None), ("wait", Some("dependency"))]);

    h.update_task(&worker, 1, "done", None, None).unwrap();
    h.dispatch_for_test(&room);
    assert_eq!(task_status(&h, 2), "queued");
    assert_eq!(task_status(&h, 3), "todo");
    assert_stages(
        &h,
        3,
        &[
            ("plan", None),
            ("wait", Some("dependency")),
            ("wait", Some("provider_busy")),
        ],
    );
}

#[test]
fn a_history_failure_does_not_block_task_dispatch() {
    let h = hub();
    let (room, _, master, _, _) = setup_room(&h);
    h.conn()
        .execute_batch(
            "CREATE TEMP TRIGGER reject_history BEFORE INSERT ON task_stage_history
         BEGIN SELECT RAISE(ABORT, 'simulated history failure'); END;",
        )
        .unwrap();
    h.create_tasks(&master, &[spec(None, "Design", "Work", None)])
        .unwrap();
    h.dispatch_for_test(&room);
    assert_eq!(task_status(&h, 1), "queued");
    assert_stages(&h, 1, &[]);
}

#[test]
fn task_records_memory_wait_and_quota_failure() {
    use crate::agents::memguard::{MemoryGuard, MemoryStatus};
    let h = hub();
    let (_, master, worker, _) = assigned_worker(&h, "Code");
    h.conn()
        .execute(
            "UPDATE members SET quota_until = unixepoch() + 7200 WHERE id = ?1",
            [master],
        )
        .unwrap();
    h.guard_memory(MemoryGuard::new(Some(15), || {
        Some(MemoryStatus {
            available: 5,
            total: 100,
        })
    }));
    let mut running = crate::agents::RunningTurns::new();
    let token = tokio_util::sync::CancellationToken::new();
    let admit = |running: &mut crate::agents::RunningTurns| {
        crate::agents::admit_agent_turn(&h, running, worker, &token)
    };
    assert!(admit(&mut running).unwrap().is_none());
    assert!(admit(&mut running).unwrap().is_none());
    h.guard_memory(MemoryGuard::off());
    let (_, turn) = admit(&mut running).unwrap().unwrap();
    h.settle_task_turn(
        worker,
        Instant::now(),
        false,
        &turn,
        None,
        Some("You’ve hit your limit. Resets in 1 hour"),
    )
    .unwrap();
    assert_eq!(task_status(&h, 1), "todo");
    assert_stages(
        &h,
        1,
        &[
            ("plan", None),
            ("wait", None),
            ("wait", Some("memory")),
            ("run", None),
            ("wait", Some("quota")),
        ],
    );
}

#[test]
fn editing_turn_reserves_writer_only_after_admission_and_releases_on_cancel() {
    let h = hub();
    let (room, master, worker, _) = assigned_worker(&h, "Code");
    let mut running = crate::agents::RunningTurns::new();
    let token = tokio_util::sync::CancellationToken::new();
    let other = tokio_util::sync::CancellationToken::new();
    let rid = h.agent_job(worker).unwrap().unwrap().room_id;
    running.insert(master, (rid, true));
    let admit = |running: &mut crate::agents::RunningTurns| {
        crate::agents::admit_agent_turn(&h, running, worker, &token)
    };
    assert!(admit(&mut running).unwrap().is_none());
    assert!(admit(&mut running).unwrap().is_none());
    assert_eq!(task_status(&h, 1), "queued");
    assert_stages(
        &h,
        1,
        &[
            ("plan", None),
            ("wait", None),
            ("wait", Some("writer_lock")),
        ],
    );
    running.clear();
    let (job, turn) = admit(&mut running).unwrap().unwrap();
    assert_eq!(turn.exec_task_id, Some(1));
    assert!(job.can_write);
    let policy = || h.write_policy(&h.conn(), worker).unwrap();
    assert_eq!(policy(), crate::permissions::WritePolicy::Full);
    assert!(
        h.members(&room)
            .unwrap()
            .iter()
            .any(|m| m.id == worker && m.writer)
    );
    let reader = crate::agents::admit_agent_turn(&h, &mut running, master, &other)
        .unwrap()
        .expect("a read turn does not wait for the writer");
    assert_eq!(reader.0.turn_access, Some(crate::agents::TurnAccess::Read));
    running.remove(&master);
    h.agent_runs
        .lock()
        .unwrap()
        .extend([(worker, token.clone()), (master, other.clone())]);
    h.task_action(1, "cancel").unwrap();
    assert!(token.is_cancelled());
    assert!(!other.is_cancelled());
    assert!(matches!(
        policy(),
        crate::permissions::WritePolicy::StrixOnly { .. }
    ));
    assert!(!h.agent_job(worker).unwrap().unwrap().can_write);
}

#[test]
fn review_runs_beside_a_writer_and_keeps_read_only_policy() {
    let h = hub();
    let (room, master, key, reviewer, _) = setup_room_with_worker(&h, "codex");
    h.update_member_labels(
        reviewer,
        &[label_id(&h, "Code"), label_id(&h, "Code review")],
        None,
        None,
    )
    .unwrap();
    h.create_tasks(
        &key,
        &[
            TaskSpec {
                provider: Some("claude".into()),
                ..spec(None, "Code", "Edit", None)
            },
            spec(None, "Code review", "Review", None),
        ],
    )
    .unwrap();
    h.dispatch_for_test(&room);
    h.post_user(&room, "@Codex review this change").unwrap();
    h.grant_full_access(&room).unwrap();
    let mut running = crate::agents::RunningTurns::new();
    let cancel = tokio_util::sync::CancellationToken::new();
    let (writer, _) = crate::agents::admit_agent_turn(&h, &mut running, master, &cancel)
        .unwrap()
        .unwrap();
    let (reader, turn) = crate::agents::admit_agent_turn(&h, &mut running, reviewer, &cancel)
        .unwrap()
        .unwrap();
    assert!(writer.can_write);
    assert_eq!(
        writer.permission_mode,
        Some(crate::permissions::RoomPermissionMode::FullAccess)
    );
    assert_eq!(turn.exec_task_id, Some(2));
    assert!(turn.woken_by_user);
    assert_eq!(reader.turn_access, Some(crate::agents::TurnAccess::Read));
    assert_eq!(
        reader.permission_mode,
        Some(crate::permissions::RoomPermissionMode::Auto)
    );
    assert!(!reader.can_write);
    assert!(!h.agent_job(reviewer).unwrap().unwrap().can_write);
    assert!(matches!(
        h.write_policy(&h.conn(), reviewer).unwrap(),
        crate::permissions::WritePolicy::StrixOnly { .. }
    ));
}

/// Admit the member's next turn after a permission decision woke it, with no task in play.
fn turn_after_permission_decision(
    decision: &str,
) -> (crate::agents::AgentJob, crate::hub::TurnStart) {
    permission_decision_turn(decision, false)
}

/// With `mid_turn`, the running turn reads the decision notice and misses the new rule,
/// so the Hub wakes the member with the "granted during the previous turn" notice instead.
fn permission_decision_turn(
    decision: &str,
    mid_turn: bool,
) -> (crate::agents::AgentJob, crate::hub::TurnStart) {
    let h = hub();
    let (room, master, _, _, _) = setup_room_with_worker(&h, "codex");
    h.grant_full_access(&room).unwrap();
    let denial = crate::permissions::Denial {
        tool_name: "Bash".into(),
        input: serde_json::json!({"command": "git push --force"}),
    };
    let before = h.max_rule_id().unwrap();
    let id = h.add_permission_requests(master, &[denial]).unwrap()[0];
    h.decide_permission(id, decision, None, None).unwrap();
    if mid_turn {
        let mark = h.turn_start(master).unwrap().inbox_mark;
        crate::tasks::settle_inbox_through(&h.conn(), master, mark, None, None).unwrap();
        assert!(
            h.notify_rules_granted_mid_turn(master, before, &[])
                .unwrap()
        );
    }
    let mut running = crate::agents::RunningTurns::new();
    let cancel = tokio_util::sync::CancellationToken::new();
    let (job, turn) = crate::agents::admit_agent_turn(&h, &mut running, master, &cancel)
        .unwrap()
        .unwrap();
    assert!(!turn.woken_by_user, "{decision}");
    assert_eq!(turn.exec_task_id, None, "{decision}");
    (job, turn)
}

#[test]
fn grant_wake_opens_a_write_turn_to_retry_the_blocked_step() {
    let (job, turn) = turn_after_permission_decision("once");
    assert!(turn.woken_by_grant);
    assert_eq!(job.turn_access, Some(crate::agents::TurnAccess::Write));
    assert!(job.can_write);
}

#[test]
fn mid_turn_grant_wake_opens_a_write_turn() {
    let (job, turn) = permission_decision_turn("once", true);
    assert!(turn.woken_by_grant);
    assert_eq!(job.turn_access, Some(crate::agents::TurnAccess::Write));
    assert!(job.can_write);
}

#[test]
fn grant_notices_include_the_mid_turn_retry_notice() {
    use crate::permissions::{is_grant_notice, is_permission_notice};
    for body in [
        "Granted permission for `Bash(ls:*)`, retry the blocked step.",
        "Đã cấp quyền `Bash(ls:*)` ngay trong lượt đang chạy.",
        "Permission for `Bash(ls:*)` was granted during the previous turn and is now active: retry the blocked step.",
        "Quyền `Bash(ls:*)` đã được cấp trong lượt trước và đang có hiệu lực: chạy lại bước bị chặn.",
    ] {
        assert!(is_grant_notice(body), "{body}");
        assert!(is_permission_notice(body), "{body}");
    }
    for body in [
        "User denied permission for `Bash(ls:*)`.",
        "Allowed once `ls` during the active turn.",
        "Permission for `Bash(ls:*)` was denied.",
    ] {
        assert!(!is_grant_notice(body), "{body}");
    }
}

#[test]
fn denial_wake_stays_a_read_turn() {
    let (job, turn) = turn_after_permission_decision("deny");
    assert!(!turn.woken_by_grant);
    assert_eq!(job.turn_access, Some(crate::agents::TurnAccess::Read));
    assert!(!job.can_write);
}

#[test]
fn task_label_controls_write_access_for_member_without_code_label() {
    for (label, access) in [
        ("Code", crate::agents::TurnAccess::Write),
        ("Testing", crate::agents::TurnAccess::Write),
        ("Design", crate::agents::TurnAccess::Write),
        ("Code review", crate::agents::TurnAccess::Read),
    ] {
        let h = hub();
        let (room, master, key, worker, _) = setup_room_with_worker(&h, "codex");
        assert!(!h.agent_job(worker).unwrap().unwrap().can_write);
        let task = TaskSpec {
            provider: Some("codex".into()),
            ..spec(None, label, "Work", None)
        };
        h.create_tasks(&key, &[task]).unwrap();
        h.dispatch_for_test(&room);
        h.grant_full_access(&room).unwrap();
        let room_id = h.room_info(&room).unwrap().id;
        let mut running = crate::agents::RunningTurns::from([(master, (room_id, true))]);
        let cancel = tokio_util::sync::CancellationToken::new();
        let admit = |running: &mut crate::agents::RunningTurns| {
            crate::agents::admit_agent_turn(&h, running, worker, &cancel)
        };
        if access.can_write() {
            assert!(admit(&mut running).unwrap().is_none(), "{label} must wait");
            running.clear();
        }
        let (job, _) = admit(&mut running).unwrap().unwrap();
        assert_eq!(job.turn_access, Some(access), "{label}");
        assert_eq!(running[&worker].1, access.can_write());
        assert_eq!(job.can_write, access.can_write());
        assert_eq!(
            h.agent_job(worker).unwrap().unwrap().can_write,
            job.can_write
        );
        assert_eq!(
            h.members(&room)
                .unwrap()
                .into_iter()
                .find(|m| m.id == worker)
                .unwrap()
                .writer,
            job.can_write
        );
        assert_eq!(
            job.permission_mode,
            Some(if access.can_write() {
                crate::permissions::RoomPermissionMode::FullAccess
            } else {
                crate::permissions::RoomPermissionMode::Auto
            })
        );
    }
}

#[test]
fn side_mentions_preserve_waiting_and_failed_tasks_and_user_answers_resume() {
    for label in ["Code", "Testing"] {
        for (reply, resumes) in [
            ("ASK @Claude help", false),
            ("ASK which color?", true),
            ("", false),
        ] {
            let h = hub();
            let (room, _, worker, key) = assigned_worker(&h, label);
            let turn = h.turn_start(worker).unwrap();
            h.begin_task_turn(worker, &turn).unwrap();
            assert!(h.agent_job(worker).unwrap().unwrap().can_write);
            h.read(&key).unwrap();
            // The empty reply uses up the last attempt, so no retry wake is left.
            h.conn()
                .execute("UPDATE tasks SET turn_failures = 2", [])
                .unwrap();
            h.settle_task_turn(
                worker,
                Instant::now(),
                false,
                &turn,
                Some((reply, None)),
                None,
            )
            .unwrap();
            let state = || {
                h.conn()
                    .query_row(
                        "SELECT status,waiting_on,note FROM tasks WHERE id=1",
                        [],
                        |r| {
                            Ok((
                                r.get::<_, String>(0)?,
                                r.get::<_, Option<String>>(1)?,
                                r.get::<_, Option<String>>(2)?,
                            ))
                        },
                    )
                    .unwrap()
            };
            let before = state();
            if resumes {
                assert_stages(
                    &h,
                    1,
                    &[
                        ("plan", None),
                        ("wait", None),
                        ("run", None),
                        ("clarify", None),
                    ],
                );
            }
            h.post_user(&room, "@Codex blue").unwrap();
            let next = h.turn_start(worker).unwrap();
            assert_eq!(next.exec_task_id, resumes.then_some(1));
            h.begin_task_turn(worker, &next).unwrap();
            assert!(h.agent_job(worker).unwrap().unwrap().can_write);
            h.read(&key).unwrap();
            h.settle_task_turn(
                worker,
                Instant::now(),
                false,
                &next,
                Some(("DONE answered", None)),
                None,
            )
            .unwrap();
            assert_eq!(state(), before);
            if reply.is_empty() {
                h.task_action(1, "retry").unwrap();
                assert_eq!(h.turn_start(worker).unwrap().exec_task_id, Some(1));
            }
        }
    }
}

#[test]
fn assignee_blocking_its_own_task_keeps_its_turn() {
    let h = hub();
    let (_, _, worker, key) = assigned_worker(&h, "Code");
    let turn = h.turn_start(worker).unwrap();
    h.begin_task_turn(worker, &turn).unwrap();
    let token = tokio_util::sync::CancellationToken::new();
    h.agent_runs.lock().unwrap().insert(worker, token.clone());
    h.update_task(&key, 1, "blocked", None, Some("need API key"))
        .unwrap();
    assert!(!token.is_cancelled());
}

#[test]
fn provider_reply_resumes_task_waiting_on_provider() {
    let h = hub();
    let (room, master, worker, key) = assigned_worker(&h, "Code");
    let turn = h.turn_start(worker).unwrap();
    h.begin_task_turn(worker, &turn).unwrap();
    h.update_task(&key, 1, "waiting", Some("provider"), Some("which schema?"))
        .unwrap();
    h.read(&key).unwrap();
    let reply = Some(("ASK @Claude which schema?", None));
    h.settle_task_turn(worker, Instant::now(), false, &turn, reply, None)
        .unwrap();
    h.post_agent(&member_key(&h, master), "@Codex use v2", None)
        .unwrap();
    assert!(!h.agents_with_work().unwrap().contains(&worker));
    assert!(!h.agents_with_work().unwrap().contains(&worker));
    assert!(h.agents_with_work_after(0).unwrap().contains(&worker));
    let resumed = h.turn_start(worker).unwrap();
    assert_eq!(resumed.exec_task_id, Some(1));
    h.begin_task_turn(worker, &resumed).unwrap();
    assert_stages(
        &h,
        1,
        &[
            ("plan", None),
            ("wait", None),
            ("run", None),
            ("wait", None),
            ("wait", Some("message_batch")),
            ("run", None),
        ],
    );
    assert!(h.room_tasks(&room).is_ok());
}

#[test]
fn user_wake_resumes_task_after_its_permission_request_expires() {
    let h = hub();
    let (room, _, worker, key) = assigned_worker(&h, "Code");
    let turn = h.turn_start(worker).unwrap();
    h.begin_task_turn(worker, &turn).unwrap();
    h.read(&key).unwrap();
    h.add_permission_requests(
        worker,
        &[crate::permissions::Denial {
            tool_name: "Bash".into(),
            input: serde_json::json!({"command":"cargo test"}),
        }],
    )
    .unwrap();
    let reply = Some(("waiting", None));
    h.settle_task_turn(worker, Instant::now(), false, &turn, reply, None)
        .unwrap();
    h.post_user(&room, "@Codex continue").unwrap();
    assert_eq!(h.turn_start(worker).unwrap().exec_task_id, None);
    h.conn()
        .execute(
            "UPDATE permission_requests SET created_at = created_at - ?1",
            [REQUEST_TTL_SECS + 60],
        )
        .unwrap();
    assert_eq!(h.turn_start(worker).unwrap().exec_task_id, Some(1));
}

#[test]
fn waiting_inside_the_turn_ends_the_write_grant() {
    let h = hub();
    let (_, _, worker, key) = assigned_worker(&h, "Testing");
    let turn = h.turn_start(worker).unwrap();
    assert_eq!(turn.exec_task_id, Some(1));
    h.begin_task_turn(worker, &turn).unwrap();
    assert!(h.agent_job(worker).unwrap().unwrap().can_write);
    h.update_task(&key, 1, "waiting", Some("user"), Some("which color?"))
        .unwrap();
    assert!(!h.agent_job(worker).unwrap().unwrap().can_write);
}

#[test]
fn permission_decision_resumes_same_task_but_side_mention_does_not() {
    let h = hub();
    let (room, _, worker, key) = assigned_worker(&h, "Code");
    let turn = h.turn_start(worker).unwrap();
    h.begin_task_turn(worker, &turn).unwrap();
    h.read(&key).unwrap();
    let req = h
        .add_permission_requests(
            worker,
            &[crate::permissions::Denial {
                tool_name: "Bash".into(),
                input: serde_json::json!({"command":"cargo test"}),
            }],
        )
        .unwrap()[0];
    h.settle_task_turn(
        worker,
        Instant::now(),
        false,
        &turn,
        Some(("waiting", None)),
        None,
    )
    .unwrap();
    h.post_user(&room, "@Codex status?").unwrap();
    let side = h.turn_start(worker).unwrap();
    assert_eq!(side.exec_task_id, None);
    h.begin_task_turn(worker, &side).unwrap();
    assert!(h.agent_job(worker).unwrap().unwrap().can_write);
    h.read(&key).unwrap();
    h.settle_task_turn(
        worker,
        Instant::now(),
        false,
        &side,
        Some(("waiting", None)),
        None,
    )
    .unwrap();
    h.decide_permission(req, "once", None, None).unwrap();
    let resumed = h.turn_start(worker).unwrap();
    assert_eq!(resumed.exec_task_id, Some(1));
    h.begin_task_turn(worker, &resumed).unwrap();
    assert!(h.agent_job(worker).unwrap().unwrap().can_write);
}

#[test]
fn review_regression_final_denial_blocks_dependents() {
    let h = hub();
    let (code, master, key, _, _) = setup_room_with_worker(&h, "codex");
    h.set_room_permission_mode(&code, crate::permissions::RoomPermissionMode::Auto)
        .unwrap();
    h.create_tasks(
        &key,
        &[
            spec(Some("code"), "Code", "Implement", None),
            spec(None, "Design", "Review", Some(vec!["code"])),
        ],
    )
    .unwrap();
    h.dispatch_for_test(&code);
    let turn = h.turn_start(master).unwrap();
    h.begin_task_turn(master, &turn).unwrap();
    h.read(&key).unwrap();
    let denial = crate::permissions::Denial {
        tool_name: "Write".into(),
        input: serde_json::json!({"file_path":"ui.txt","content":"change"}),
    };
    assert!(h.add_turn_denials(master, &[denial], 0).unwrap().is_empty());
    h.settle_task_turn(
        master,
        Instant::now(),
        false,
        &turn,
        Some(("The file could not be changed.", None)),
        None,
    )
    .unwrap();
    assert_eq!(task_status(&h, turn.task_id.unwrap()), "blocked");
    assert_eq!(task_status(&h, 2), "todo");
}

#[tokio::test]
async fn review_regression_invalid_edits_keep_dependents_waiting() {
    for input in [
        serde_json::json!({"file_path":"ui.txt"}),
        serde_json::json!({"file_path":"ui.txt","content":"x".repeat(20_001)}),
    ] {
        check_denial(input, false, "Code").await;
    }
}

#[tokio::test]
async fn review_regression_denial_keeps_dependents_waiting() {
    check_denial(
        serde_json::json!({"file_path":"ui.txt","content":"change"}),
        true,
        "Code",
    )
    .await;
}

#[tokio::test]
async fn writer_policy_denial_keeps_dependents_waiting() {
    check_denial(
        serde_json::json!({"file_path":"ui.txt","content":"change"}),
        false,
        "Code review",
    )
    .await;
}

async fn check_denial(input: serde_json::Value, expect_card: bool, label: &str) {
    use crate::permissions::{PromptOutcome, RoomPermissionMode};
    let h = std::sync::Arc::new(hub());
    let (code, master, key, _, _) = setup_room_with_worker(&h, "codex");
    h.set_room_permission_mode(&code, RoomPermissionMode::Auto)
        .unwrap();
    h.create_tasks(
        &key,
        &[
            TaskSpec {
                provider: Some("claude".into()),
                ..spec(Some("code"), label, "Implement", None)
            },
            spec(None, "Design", "Review", Some(vec!["code"])),
        ],
    )
    .unwrap();
    h.dispatch_for_test(&code);
    let turn = h.turn_start(master).unwrap();
    h.begin_task_turn(master, &turn).unwrap();
    h.read(&key).unwrap();
    let request =
        h.ask_permission_in_turn(&key, "Write", &input, std::time::Duration::from_secs(2));
    let deny = async {
        if !expect_card {
            return;
        }
        loop {
            if let Some(card) = h.permission_requests(&code).unwrap().first() {
                h.decide_permission(card.id, "deny", None, None).unwrap();
                break;
            }
            tokio::task::yield_now().await;
        }
    };
    let (answer, ()) = tokio::time::timeout(std::time::Duration::from_secs(3), async {
        tokio::join!(request, deny)
    })
    .await
    .unwrap();
    assert!(matches!(answer.unwrap(), PromptOutcome::Deny(_)));
    assert_eq!(
        h.permission_requests(&code).unwrap().is_empty(),
        !expect_card
    );
    h.settle_task_turn(
        master,
        Instant::now(),
        false,
        &turn,
        Some(("The edit was declined.", None)),
        None,
    )
    .unwrap();
    assert_eq!(task_status(&h, turn.task_id.unwrap()), "blocked");
    assert_eq!(task_status(&h, 2), "todo");
}

#[test]
fn sequential_dependency_chain_runs_and_reports_master_once() {
    let h = hub();
    let (code, claude, ck, agy, ak) = setup_room(&h);
    // It's not Master who doesn't create jobs.
    assert!(
        h.create_tasks(&ak, &[spec(None, "Design", "x", None)])
            .unwrap_err()
            .to_string()
            .contains("Only the Master can create tasks")
    );

    // The master takes user feedback and creates a three-step process: Design (Agy) -> Code (Claude) -> Design review (Agy).
    h.post_user(&code, "Redesign the login page").unwrap();
    let m_turn = h.turn_start(claude).unwrap();
    h.begin_task_turn(claude, &m_turn).unwrap();
    h.read(&ck).unwrap();

    let created = h
        .create_tasks(
            &ck,
            &[
                spec(Some("ui"), "Design", "Design login", None),
                spec(Some("code"), "Code", "Code Login", Some(vec!["ui"])),
                spec(
                    Some("rev"),
                    "Design review",
                    "Review login",
                    Some(vec!["code"]),
                ),
            ],
        )
        .unwrap();
    assert!(
        created.contains("(ui)") && created.contains("(code)") && created.contains("(rev)"),
        "{created}"
    );
    // The Master is an open Strix agent, so he hasn't been assigned until the end of his tour.
    let plans = h.room_tasks(&code).unwrap();
    assert_eq!(
        plans[0]
            .tasks
            .iter()
            .map(|t| t.state.as_str())
            .collect::<Vec<_>>(),
        ["todo", "waiting_dep", "waiting_dep"]
    );
    assert_eq!(plans[0].tasks[1].waiting_for.as_deref(), Some("Design"));

    let master_msg = h
        .post_turn_reply(claude, &m_turn, "I created three tasks.")
        .unwrap()
        .unwrap();
    h.settle_task_turn(
        claude,
        Instant::now(),
        false,
        &m_turn,
        Some(("I created three tasks.", None)),
        None,
    )
    .unwrap();

    // The Master's message has no task_id and plans.message_id points to it.
    let msgs = h.messages(&code, 0).unwrap();
    let m_view = msgs.iter().find(|m| m.id == master_msg).unwrap();
    assert_eq!(m_view.task_id, None);
    let plans = h.room_tasks(&code).unwrap();
    assert_eq!(plans[0].message_id, Some(master_msg));
    assert_eq!(plans[0].tasks[0].state, "queued");
    assert!(!h.has_wake(claude).unwrap());
    assert!(h.has_wake(agy).unwrap());

    // Thing one: Antigravity does the design, attach the file and then responds -> assignment two to Claude, Master is not awake.
    let t1_turn = h.turn_start(agy).unwrap();
    assert!(!t1_turn.woken_by_user);
    h.begin_task_turn(agy, &t1_turn).unwrap();
    let brief1 = h.read(&ak).unwrap();
    assert!(
        brief1.contains("## Your task") && brief1.contains("#1 (Design): Design login"),
        "{brief1}"
    );
    h.post_turn_reply(
        agy,
        &t1_turn,
        "DONE design complete .strix/canvas/login/Main.html",
    )
    .unwrap();
    h.settle_task_turn(
        agy,
        Instant::now(),
        false,
        &t1_turn,
        Some(("DONE design complete .strix/canvas/login/Main.html", None)),
        None,
    )
    .unwrap();
    assert!(!h.has_wake(agy).unwrap());
    assert!(h.has_wake(claude).unwrap());

    // Thing 2: Claude makes the Code; briefing must depend on the #1+ note.
    let t2_turn = h.turn_start(claude).unwrap();
    h.begin_task_turn(claude, &t2_turn).unwrap();
    let brief2 = h.read(&ck).unwrap();
    assert!(
        brief2.contains("## Your task") && brief2.contains("#2 (Code): Code Login"),
        "{brief2}"
    );
    assert!(
        brief2.contains("- Depends on #1 (Design): Design login"),
        "{brief2}"
    );
    assert!(brief2.contains("DONE design complete"), "{brief2}");
    h.post_turn_reply(claude, &t2_turn, "DONE implementation complete")
        .unwrap();
    h.settle_task_turn(
        claude,
        Instant::now(),
        false,
        &t2_turn,
        Some(("DONE implementation complete", None)),
        None,
    )
    .unwrap();
    assert!(h.has_wake(agy).unwrap());
    assert!(!h.has_wake(claude).unwrap());

    // Action 3: Antigravity control completed -> plan completed, reported_at is set and only mastered once.
    let t3_turn = h.turn_start(agy).unwrap();
    h.begin_task_turn(agy, &t3_turn).unwrap();
    h.read(&ak).unwrap();
    h.post_turn_reply(agy, &t3_turn, "DONE meets requirements")
        .unwrap();
    h.settle_task_turn(
        agy,
        Instant::now(),
        false,
        &t3_turn,
        Some(("DONE meets requirements", None)),
        None,
    )
    .unwrap();
    assert!(h.has_wake(claude).unwrap());
    assert!(!h.has_wake(agy).unwrap());
    let reported: Option<i64> = h
        .conn()
        .query_row("SELECT reported_at FROM plans WHERE id = 1", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert!(reported.is_some());
    let report_msgs: Vec<_> = h
        .messages(&code, 0)
        .unwrap()
        .into_iter()
        .filter(|m| m.body.starts_with(PLAN_REPORT_PREFIX))
        .collect();
    assert_eq!(report_msgs.len(), 1);
    assert_eq!(report_msgs[0].task_id, None);
}

#[test]
fn rejects_cycles_duplicate_refs_and_missing_labels() {
    let h = hub();
    let (code, _, ck, _, _) = setup_room(&h);

    let err_cycle = h
        .create_tasks(
            &ck,
            &[
                spec(Some("a"), "Code", "A", Some(vec!["b"])),
                spec(Some("b"), "Design", "B", Some(vec!["a"])),
            ],
        )
        .unwrap_err()
        .to_string();
    assert!(err_cycle.contains("cycle"), "{err_cycle}");

    let err_dup = h
        .create_tasks(
            &ck,
            &[
                spec(Some("a"), "Code", "A", None),
                spec(Some("a"), "Design", "B", None),
            ],
        )
        .unwrap_err()
        .to_string();
    assert!(err_dup.contains("Duplicate"), "{err_dup}");

    let err_label = h
        .create_tasks(&ck, &[spec(None, "Nonexistent", "Review", None)])
        .unwrap_err()
        .to_string();
    assert!(err_label.contains("Unknown label"), "{err_label}");
    assert!(h.room_tasks(&code).unwrap().is_empty());
}

#[test]
fn assigns_without_label_holder_to_active_member() {
    let h = hub();
    let (code, claude, ck, agy, _) = setup_room(&h);
    // Neither member holds "Code review" -> falls back to non-Master active member (agy).
    h.create_tasks(&ck, &[spec(None, "Code review", "Review", None)])
        .unwrap();
    // Explicit provider without the label -> assigns to that active member (claude).
    h.create_tasks(
        &ck,
        &[TaskSpec {
            ref_id: None,
            label: "Design".into(),
            provider: Some("claude".into()),
            title: "Explicit provider".into(),
            brief: None,
            after: None,
        }],
    )
    .unwrap();
    let plans = h.room_tasks(&code).unwrap();
    assert_eq!(plans[0].tasks[0].member_id, agy);
    assert_eq!(plans[1].tasks[0].member_id, claude);
}

fn count_rows(h: &Hub, table: &str) -> i64 {
    h.conn()
        .query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0))
        .unwrap()
}

/// The number of plans/tasks/task_deps rows, to compare before and after a rejected command.
fn db_counts(h: &Hub) -> (i64, i64, i64) {
    (
        count_rows(h, "plans"),
        count_rows(h, "tasks"),
        count_rows(h, "task_deps"),
    )
}

fn err_of(h: &Hub, key: &str, specs: &[TaskSpec]) -> String {
    h.create_tasks(key, specs).unwrap_err().to_string()
}

#[test]
fn rejects_cross_room_cancelled_self_and_unknown_dependencies() {
    let h = hub();
    let (_, claude, ck, agy, _) = setup_room(&h);
    // Second room has a job #1; first room has no job yet.
    let (_, _, ck2, _, _) = setup_room(&h);
    h.create_tasks(&ck2, &[spec(None, "Design", "Task in another room", None)])
        .unwrap();
    let before = db_counts(&h);

    // Depends on the other room's function -> "not found" (both #N and N).
    for item in ["#1", "1"] {
        let e = err_of(&h, &ck, &[spec(None, "Code", "A", Some(vec![item]))]);
        assert!(e.contains("Dependency") && e.contains(item), "{e}");
    }
    // The ID doesn't exist and the non-number string is the same error.
    for item in ["#999", "abc"] {
        let e = err_of(&h, &ck, &[spec(None, "Code", "A", Some(vec![item]))]);
        assert!(e.contains("Dependency"), "{e}");
    }
    // Self-reliance (qua ref).
    let e = err_of(
        &h,
        &ck,
        &[spec(Some("a"), "Code", "Self-reference", Some(vec!["a"]))],
    );
    assert!(
        e.contains("cannot depend on itself") && e.contains("Self-reference"),
        "{e}"
    );
    assert_eq!(db_counts(&h), before);
    assert!(!h.has_wake(claude).unwrap() && !h.has_wake(agy).unwrap());

    // Depending on whether it's been rejected, it's not.
    h.create_tasks(
        &ck,
        &[
            spec(None, "Design", "Will cancel", None),
            spec(None, "Code", "Keep", None),
        ],
    )
    .unwrap();
    let tasks_of_room: Vec<i64> = h
        .conn()
        .prepare(
            "SELECT t.id FROM tasks t JOIN plans p ON p.id = t.plan_id
             WHERE p.room_id = (SELECT room_id FROM members WHERE id = ?1) ORDER BY t.id",
        )
        .unwrap()
        .query_map([claude], |r| r.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    let (cancelled, kept) = (tasks_of_room[0], tasks_of_room[1]);
    h.update_task(&ck, cancelled, "cancelled", None, None)
        .unwrap();
    let before = db_counts(&h);
    let item = format!("#{cancelled}");
    let e = err_of(
        &h,
        &ck,
        &[spec(None, "Code", "B", Some(vec![item.as_str()]))],
    );
    assert!(e.contains("was cancelled") && e.contains(&item), "{e}");
    assert_eq!(db_counts(&h), before);
    h.create_tasks(
        &ck,
        &[spec(
            None,
            "Code",
            "C",
            Some(vec![format!("#{kept}").as_str()]),
        )],
    )
    .unwrap();
}

#[test]
fn batch_ref_beats_existing_task_id() {
    let h = hub();
    let (_, _, ck, _, _) = setup_room(&h);
    // I'm ready for the #1... #3.
    h.create_tasks(
        &ck,
        &[
            spec(None, "Design", "Old 1", None),
            spec(None, "Design", "Old 2", None),
            spec(None, "Design", "Old 3", None),
        ],
    )
    .unwrap();
    // The batch has a ref "3" (fact #4) and the dependent #5 is "3": it must indicate #4 rather than #3 available.
    // The #6 depends on the "#3" -> indicates the available work (ref only matches the "3" string).
    h.create_tasks(
        &ck,
        &[
            spec(Some("3"), "Design", "Ref ba", None),
            spec(None, "Code", "Theo ref", Some(vec!["3"])),
            spec(None, "Code", "Theo id", Some(vec!["#3"])),
        ],
    )
    .unwrap();
    let deps: Vec<(i64, i64)> = h
        .conn()
        .prepare("SELECT task_id, depends_on FROM task_deps ORDER BY task_id")
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(deps, [(5, 4), (6, 3)]);
}

#[test]
fn duplicate_after_entries_and_repeated_existing_id_insert_one_edge() {
    let h = hub();
    let (_, _, ck, _, _) = setup_room(&h);
    h.create_tasks(&ck, &[spec(None, "Design", "Old", None)])
        .unwrap();
    h.create_tasks(
        &ck,
        &[
            spec(Some("a"), "Design", "A", None),
            spec(None, "Code", "B", Some(vec!["a", " a ", "#1", "1", ""])),
        ],
    )
    .unwrap();
    assert_eq!(count_rows(&h, "task_deps"), 2);
}

#[test]
fn failed_validation_leaves_db_untouched() {
    let h = hub();
    let (_, claude, ck, agy, _) = setup_room(&h);
    h.create_tasks(&ck, &[spec(None, "Design", "Existing", None)])
        .unwrap();
    let before = db_counts(&h);
    // Cycle on the second and third, the first is valid: no missteps on the first.
    let e = err_of(
        &h,
        &ck,
        &[
            spec(None, "Design", "Valid", None),
            spec(Some("a"), "Code", "A", Some(vec!["b"])),
            spec(Some("b"), "Design", "B", Some(vec!["a"])),
        ],
    );
    assert!(e.contains("cycle"), "{e}");
    assert_eq!(db_counts(&h), before);
    assert!(!h.has_wake(claude).unwrap() && !h.has_wake(agy).unwrap());
}

#[test]
fn insert_failure_rolls_back_plan_and_tasks() {
    let h = hub();
    let (_, claude, ck, agy, _) = setup_room(&h);
    h.create_tasks(&ck, &[spec(None, "Design", "Existing", None)])
        .unwrap();
    let before = db_counts(&h);
    h.conn()
        .execute_batch(
            "CREATE TRIGGER fail_dep BEFORE INSERT ON task_deps
             BEGIN SELECT RAISE(ABORT, 'x'); END;",
        )
        .unwrap();
    let e = err_of(
        &h,
        &ck,
        &[
            spec(Some("a"), "Design", "A", None),
            spec(None, "Code", "B", Some(vec!["a"])),
        ],
    );
    assert!(e.contains('x'), "{e}");
    // Plans and actions were inserted before the error was completed.
    assert_eq!(db_counts(&h), before);
    assert!(!h.has_wake(claude).unwrap() && !h.has_wake(agy).unwrap());

    // The trigger is the same as normal: the lock and the connection are still in use.
    h.conn().execute_batch("DROP TRIGGER fail_dep").unwrap();
    h.create_tasks(
        &ck,
        &[
            spec(Some("a"), "Design", "A", None),
            spec(None, "Code", "B", Some(vec!["a"])),
        ],
    )
    .unwrap();
    assert_eq!(count_rows(&h, "plans"), before.0 + 1);
}

#[test]
fn cascade_cancel_and_member_remove_and_label_loss() {
    let h = hub();
    let (code, claude, ck, agy, _) = setup_room(&h);
    h.create_tasks(
        &ck,
        &[
            spec(Some("t1"), "Design", "UI", None),
            spec(Some("t2"), "Code", "Code", Some(vec!["t1"])),
            spec(Some("t3"), "Testing", "Test", Some(vec!["t2"])),
        ],
    )
    .unwrap();
    // Destroy t1 -> t2 and t3 are disconnected, reporting plan complete.
    h.update_task(&ck, 1, "cancelled", None, Some("drop"))
        .unwrap();
    let tasks = &h.room_tasks(&code).unwrap()[0].tasks;
    assert_eq!(tasks[0].state, "cancelled");
    assert_eq!(tasks[1].state, "cancelled");
    assert_eq!(tasks[2].state, "cancelled");
    h.read(&ck).unwrap();

    // Create Plan 2: Miss the Design label -> todo task stays with its assignee.
    h.create_tasks(
        &ck,
        &[
            spec(Some("a1"), "Code", "Step 1", None),
            spec(Some("a2"), "Design", "Step 2", Some(vec!["a1"])),
        ],
    )
    .unwrap();
    h.read(&ck).unwrap();
    h.update_member_labels(agy, &[label_id(&h, "Design review")], None, None)
        .unwrap();
    let plan2 = &h.room_tasks(&code).unwrap()[1].tasks;
    assert_eq!(plan2[1].state, "waiting_dep");
    assert_eq!(plan2[1].note, None);
    assert_eq!(plan2[1].member_id, agy);

    // Members are still open -> open are cancelled and dependencies are cancelled.
    h.update_member_labels(agy, &[label_id(&h, "Design")], None, None)
        .unwrap();
    h.read(&ck).unwrap();
    h.create_tasks(
        &ck,
        &[
            spec(Some("b1"), "Design", "New 1", None),
            spec(Some("b2"), "Code", "New 2", Some(vec!["b1"])),
        ],
    )
    .unwrap();
    h.read(&ck).unwrap();
    h.remove_member(agy).unwrap();
    let plan3 = &h.room_tasks(&code).unwrap()[2].tasks;
    assert_eq!(plan3[0].member_id, claude);
    assert_ne!(plan3[0].state, "cancelled");
    assert_eq!(plan3[1].state, "waiting_dep");
    let moved = format!("Task #{} moved from", plan3[0].id);
    assert_eq!(count_messages(&h, &code, &moved), 1);
}

#[test]
fn turn_status_table_covers_every_outcome() {
    let h = hub();
    let (code, _claude, ck, agy, ak) = setup_room(&h);
    h.create_tasks(&ck, &[spec(None, "Design", "Task 1", None)])
        .unwrap();
    h.dispatch_for_test(&code);
    h.read(&ak).unwrap();

    // Reports in either language leave the plan's queued tasks alone.
    let rid = h.room_info(&code).unwrap().id;
    for prefix in [PLAN_REPORT_PREFIX, LEGACY_PLAN_REPORT_PREFIX] {
        let report = insert_message(
            &h.conn(),
            rid,
            None,
            MessageKind::Event,
            &format!("{prefix}99 complete: ok"),
            None,
            None,
        )
        .unwrap();
        h.conn()
            .execute(
                "INSERT INTO inbox(member_id, message_id, wake) VALUES (?1, ?2, 1)",
                params![agy, report],
            )
            .unwrap();
    }
    let report_turn = h.turn_start(agy).unwrap();
    assert!(report_turn.is_plan_report_only);
    h.begin_task_turn(agy, &report_turn).unwrap();
    assert_eq!(h.room_tasks(&code).unwrap()[0].tasks[0].state, "queued");
    h.settle_task_turn(
        agy,
        Instant::now(),
        false,
        &report_turn,
        Some(("ok", None)),
        None,
    )
    .unwrap();
    assert_eq!(h.room_tasks(&code).unwrap()[0].tasks[0].state, "queued");
    h.read(&ak).unwrap();

    h.reset_interrupted_tasks().unwrap();
    // 2. stopped (cancelled) -> return to queued and have a wake message.
    let t = h.turn_start(agy).unwrap();
    h.begin_task_turn(agy, &t).unwrap();
    assert_eq!(h.room_tasks(&code).unwrap()[0].tasks[0].state, "running");
    h.settle_task_turn(agy, Instant::now(), true, &t, None, None)
        .unwrap();
    assert_eq!(h.room_tasks(&code).unwrap()[0].tasks[0].state, "queued");
    assert!(h.has_wake(agy).unwrap());

    // 3. error -> failed.
    let t = h.turn_start(agy).unwrap();
    h.begin_task_turn(agy, &t).unwrap();
    h.read(&ak).unwrap();
    h.settle_task_turn(agy, Instant::now(), false, &t, None, Some("timed out"))
        .unwrap();
    let view = &h.room_tasks(&code).unwrap()[0].tasks[0];
    assert_eq!(view.state, "failed");
    assert_eq!(view.note.as_deref(), Some("timed out"));

    // 4. pending permission -> running / needs_user.
    h.task_action(1, "retry").unwrap();
    let t = h.turn_start(agy).unwrap();
    h.begin_task_turn(agy, &t).unwrap();
    h.read(&ak).unwrap();
    h.request_permission(&ak, "Bash", "npm test", None).unwrap();
    h.settle_task_turn(
        agy,
        Instant::now(),
        false,
        &t,
        Some(("waiting for approval", None)),
        None,
    )
    .unwrap();
    let view = &h.room_tasks(&code).unwrap()[0].tasks[0];
    assert_eq!(view.state, "needs_user");
    h.decide_permission(1, "deny", None, None).unwrap();

    // 5. ASK no @ -> running + needs_user (waiting_on = user).
    let t = h.turn_start(agy).unwrap();
    h.begin_task_turn(agy, &t).unwrap();
    h.settle_task_turn(
        agy,
        Instant::now(),
        false,
        &t,
        Some(("ASK which color should I use?", None)),
        None,
    )
    .unwrap();
    assert_eq!(h.room_tasks(&code).unwrap()[0].tasks[0].state, "needs_user");

    h.read(&ak).unwrap();
    h.post_user(&code, "@Antigravity blue").unwrap();
    // A user-triggered turn explicitly changes the wait from user to provider.
    let t = h.turn_start(agy).unwrap();
    h.begin_task_turn(agy, &t).unwrap();
    h.read(&ak).unwrap();
    h.update_task(
        &ak,
        1,
        "waiting",
        Some("provider"),
        Some("ASK @Claude which API?"),
    )
    .unwrap();
    h.settle_task_turn(
        agy,
        Instant::now(),
        false,
        &t,
        Some(("ASK @Claude which API?", None)),
        None,
    )
    .unwrap();
    let view = &h.room_tasks(&code).unwrap()[0].tasks[0];
    assert_eq!(view.state, "waiting_provider");
    assert_eq!(view.waiting_for.as_deref(), Some("Claude"));

    // hub_task_update is respected at the end of the turn.
    let t = h.turn_start(agy).unwrap();
    h.begin_task_turn(agy, &t).unwrap();
    h.update_task(&ak, 1, "blocked", None, Some("missing documentation"))
        .unwrap();
    h.settle_task_turn(
        agy,
        Instant::now(),
        false,
        &t,
        Some(("DONE by mistake", None)),
        None,
    )
    .unwrap();
    let view = &h.room_tasks(&code).unwrap()[0].tasks[0];
    assert_eq!(view.state, "blocked");
    assert_eq!(view.note.as_deref(), Some("missing documentation"));

    // BLOCKED from answer -> blocked.
    h.task_action(1, "retry").unwrap();
    let t = h.turn_start(agy).unwrap();
    h.begin_task_turn(agy, &t).unwrap();
    h.read(&ak).unwrap();
    h.settle_task_turn(
        agy,
        Instant::now(),
        false,
        &t,
        Some(("BLOCKED API is missing", None)),
        None,
    )
    .unwrap();
    assert_eq!(h.room_tasks(&code).unwrap()[0].tasks[0].state, "blocked");

    // Nine, empty response -> failed.
    h.task_action(1, "retry").unwrap();
    let t = h.turn_start(agy).unwrap();
    h.begin_task_turn(agy, &t).unwrap();
    h.read(&ak).unwrap();
    h.settle_task_turn(agy, Instant::now(), false, &t, Some(("   ", None)), None)
        .unwrap();
    let view = &h.room_tasks(&code).unwrap()[0].tasks[0];
    assert_eq!(view.state, "failed");
    assert_eq!(view.note.as_deref(), Some("Empty response"));

    // 10. Normal response after an explicit retry -> done.
    h.task_action(1, "retry").unwrap();
    let t = h.turn_start(agy).unwrap();
    h.begin_task_turn(agy, &t).unwrap();
    h.settle_task_turn(
        agy,
        Instant::now(),
        false,
        &t,
        Some(("DONE finished", None)),
        None,
    )
    .unwrap();
    assert_eq!(h.room_tasks(&code).unwrap()[0].tasks[0].state, "done");
}

fn task_status(h: &Hub, id: i64) -> String {
    h.conn()
        .query_row("SELECT status FROM tasks WHERE id = ?1", [id], |r| r.get(0))
        .unwrap()
}

#[test]
fn settle_skips_removed_member_but_still_dispatches_and_consumes_marker() {
    let h = hub();
    let (code, claude, ck, agy, ak) = setup_room(&h);
    h.create_tasks(&ck, &[spec(None, "Design", "Task A", None)])
        .unwrap();
    h.dispatch_for_test(&code);
    // Claude's B was not delivered (todo) until the next delivery.
    h.create_tasks(&ck, &[spec(None, "Code", "Task B", None)])
        .unwrap();
    let t = h.turn_start(agy).unwrap();
    h.begin_task_turn(agy, &t).unwrap();
    h.read(&ak).unwrap();
    assert_eq!(task_status(&h, 1), "running");
    assert_eq!(task_status(&h, 2), "todo");

    // Members are marked removed at the end of the turn: their jobs remain intact.
    h.conn()
        .execute("UPDATE members SET status = 'removed' WHERE id = ?1", [agy])
        .unwrap();
    h.task_updated_in_turn
        .lock()
        .unwrap()
        .insert(agy, [1].into());
    h.settle_task_turn(
        agy,
        Instant::now(),
        false,
        &t,
        Some(("DONE xong", None)),
        None,
    )
    .unwrap();
    assert_eq!(task_status(&h, 1), "running");
    // ...but the Hub still hands over the next task to the other members and wakes them up.
    assert_eq!(task_status(&h, 2), "queued");
    assert!(h.has_wake(claude).unwrap());
    // Marker is consumed even if the update is ignored.
    assert!(h.task_updated_in_turn.lock().unwrap().get(&agy).is_none());
}

#[test]
fn restart_waits_for_antigravity_card_decision() {
    for decision in ["once", "deny"] {
        let h = hub();
        let (code, _, ck, agy, ak) = setup_room(&h);
        h.create_tasks(&ck, &[spec(None, "Design", "Task 1", None)])
            .unwrap();
        h.dispatch_for_test(&code);
        let turn = h.turn_start(agy).unwrap();
        h.begin_task_turn(agy, &turn).unwrap();
        h.read(&ak).unwrap();
        h.request_permission(&ak, "Bash", "gh issue create", None)
            .unwrap();
        let id = h.permission_requests(&code).unwrap()[0].id;
        h.reset_interrupted_turns().unwrap();
        assert_eq!(task_status(&h, 1), "running");
        assert!(!h.has_wake(agy).unwrap());
        h.decide_permission(id, decision, None, None).unwrap();
        assert!(h.has_wake(agy).unwrap());
    }
}

#[test]
fn settle_ignores_permission_request_older_than_ttl() {
    let h = hub();
    let (code, _claude, ck, agy, ak) = setup_room(&h);
    h.create_tasks(&ck, &[spec(None, "Design", "Task 1", None)])
        .unwrap();
    h.dispatch_for_test(&code);
    let t = h.turn_start(agy).unwrap();
    h.begin_task_turn(agy, &t).unwrap();
    h.read(&ak).unwrap();
    h.request_permission(&ak, "Bash", "npm test", None).unwrap();
    assert!(has_pending_for_task(&h.conn(), 1).unwrap());
    // 24 hour deadline: no more waiting, treatment as usual.
    h.conn()
        .execute(
            "UPDATE permission_requests SET created_at = unixepoch() - ?1",
            [REQUEST_TTL_SECS + 10],
        )
        .unwrap();
    assert!(!has_pending_for_task(&h.conn(), 1).unwrap());
    h.settle_task_turn(
        agy,
        Instant::now(),
        false,
        &t,
        Some(("DONE finished", None)),
        None,
    )
    .unwrap();
    assert_eq!(task_status(&h, 1), "done");
}

#[test]
fn settle_ignores_marker_pointing_to_other_task() {
    let h = hub();
    let (code, _claude, ck, agy, ak) = setup_room(&h);
    h.create_tasks(&ck, &[spec(None, "Design", "Task 1", None)])
        .unwrap();
    h.dispatch_for_test(&code);
    let t = h.turn_start(agy).unwrap();
    h.begin_task_turn(agy, &t).unwrap();
    h.read(&ak).unwrap();
    // Marker refers to the other thing being chosen: ignore, deal with the answer.
    h.task_updated_in_turn
        .lock()
        .unwrap()
        .insert(agy, [999].into());
    h.settle_task_turn(
        agy,
        Instant::now(),
        false,
        &t,
        Some(("BLOCKED API is missing", None)),
        None,
    )
    .unwrap();
    assert_eq!(task_status(&h, 1), "blocked");
    assert!(h.task_updated_in_turn.lock().unwrap().get(&agy).is_none());
}

#[test]
fn message_grouping_and_asker_wake_follow_section_5() {
    let h = hub();
    let (code, claude, ck, agy, ak) = setup_room(&h);
    h.create_tasks(&ck, &[spec(None, "Design", "Design the home page", None)])
        .unwrap();
    h.dispatch_for_test(&code);
    h.read(&ck).unwrap();

    // Antigravity is running to #1.
    let t = h.turn_start(agy).unwrap();
    h.begin_task_turn(agy, &t).unwrap();
    h.read(&ak).unwrap();

    // messages is usually in turn -> receive task_id = Some(1).
    h.post_agent(&ak, "WIP working on the design", None)
        .unwrap();
    let last = h.messages(&code, 0).unwrap().pop().unwrap();
    assert_eq!(last.task_id, Some(1));

    // BLOCKED no @ -> task_id = None (now in main chat), and does not wake up the Master according to the old rules.
    let mid = h
        .post_turn_reply(agy, &t, "BLOCKED missing font")
        .unwrap()
        .unwrap();
    let msg = h.messages(&code, mid - 1).unwrap().remove(0);
    assert_eq!(msg.task_id, None);
    assert!(!h.has_wake(claude).unwrap());

    // ASK @Claude -> hold task_id = Some(1) and set waiting_on = 'provider'.
    h.settle_task_turn(
        agy,
        Instant::now(),
        false,
        &t,
        Some(("ASK @Claude which font?", None)),
        None,
    )
    .unwrap();
    // Put the one back to waiting_on = provider.
    let t2 = h.turn_start(agy).unwrap();
    h.begin_task_turn(agy, &t2).unwrap();
    let ask_id = h
        .post_turn_reply(agy, &t2, "ASK @Claude which font should I use?")
        .unwrap()
        .unwrap();
    assert_eq!(h.messages(&code, ask_id - 1).unwrap()[0].task_id, Some(1));
    h.settle_task_turn(
        agy,
        Instant::now(),
        false,
        &t2,
        Some(("ASK @Claude which font should I use?", None)),
        None,
    )
    .unwrap();

    // Claude answers the question in #1 without @Antigravity -> still waking up Antigravity and inheriting task_id = Some(1).
    let ct = h.turn_start(claude).unwrap();
    assert_eq!(ct.inherited_task_id, Some(1));
    assert_eq!(ct.ask_asker_member_id, Some(agy));
    h.begin_task_turn(claude, &ct).unwrap();
    h.read(&ck).unwrap();
    h.read(&ak).unwrap();
    let ans_id = h
        .post_turn_reply(claude, &ct, "Use Be Vietnam Pro.")
        .unwrap()
        .unwrap();
    assert_eq!(h.messages(&code, ans_id - 1).unwrap()[0].task_id, Some(1));
    assert!(h.has_wake(agy).unwrap());
    h.settle_task_turn(
        claude,
        Instant::now(),
        false,
        &ct,
        Some(("Use Be Vietnam Pro.", None)),
        None,
    )
    .unwrap();

    // Pass the user call -> task_id = None even if it is open.
    h.read(&ak).unwrap();
    h.post_user(&code, "@Antigravity briefly explain").unwrap();
    let ut = h.turn_start(agy).unwrap();
    assert!(ut.woken_by_user);
    h.begin_task_turn(agy, &ut).unwrap();
    h.read(&ak).unwrap();
    let ureply = h
        .post_turn_reply(agy, &ut, "Brief explanation.")
        .unwrap()
        .unwrap();
    assert_eq!(h.messages(&code, ureply - 1).unwrap()[0].task_id, None);
}

#[test]
fn reset_interrupted_tasks_requeues_running_and_adds_missing_wake() {
    let h = hub();
    let (code, _claude, ck, agy, ak) = setup_room(&h);
    h.create_tasks(
        &ck,
        &[
            spec(Some("a"), "Design", "Task A", None),
            spec(Some("b"), "Code", "Task B", None),
        ],
    )
    .unwrap();
    h.dispatch_for_test(&code);
    let t = h.turn_start(agy).unwrap();
    h.begin_task_turn(agy, &t).unwrap();
    h.read(&ak).unwrap();
    assert!(!h.has_wake(agy).unwrap());
    assert_eq!(h.room_tasks(&code).unwrap()[0].tasks[0].state, "running");

    // Reset: the running of the agent Strix opens in queued, creating wake notifications if missing; the running of the other session remains the same.
    let count = h.reset_interrupted_tasks().unwrap();
    assert_eq!(count, 1);
    assert_eq!(h.reset_interrupted_tasks().unwrap(), 0);
    assert_eq!(h.room_tasks(&code).unwrap()[0].tasks[0].state, "queued");
    assert!(h.has_wake(agy).unwrap());
}

#[test]
fn attach_and_provider_selection_and_limit_and_activity_work() {
    let proj = tempfile::tempdir().unwrap();
    let h = hub();
    let room = h
        .create_labels_room(
            proj.path().to_str().unwrap(),
            &[
                NewRoomProvider {
                    provider: "claude".into(),
                    master: true,
                    label_ids: vec![label_id(&h, "Planning"), label_id(&h, "Code")],
                    model: None,
                    effort: None,
                },
                NewRoomProvider {
                    provider: "antigravity".into(),
                    master: false,
                    label_ids: vec![label_id(&h, "Design"), label_id(&h, "Code")],
                    model: None,
                    effort: None,
                },
            ],
        )
        .unwrap();
    let ms = h.members(&room.code).unwrap();
    let claude = ms.iter().find(|m| m.label == "Claude").unwrap().id;
    let agy = ms.iter().find(|m| m.label == "Antigravity").unwrap().id;
    let ck = member_key(&h, claude);
    let ak = member_key(&h, agy);
    h.read(&ck).unwrap();
    h.read(&ak).unwrap();

    h.create_tasks(
        &ck,
        &[
            spec(Some("d"), "Design", "Design the UI", None),
            spec(Some("c"), "Code", "Implement", Some(vec!["d"])),
        ],
    )
    .unwrap();
    h.dispatch_for_test(&room.code);
    let plans = h.room_tasks(&room.code).unwrap();
    assert_eq!(plans[0].tasks[1].member_id, claude);

    // Antigravity runs the task 1, records the activity and sends the attachment file -> install task_id = 1.
    std::fs::write(proj.path().join("ui.html"), "<div>ok</div>").unwrap();
    let t1 = h.turn_start(agy).unwrap();
    h.begin_task_turn(agy, &t1).unwrap();
    h.read(&ak).unwrap();
    {
        let _act = h.begin_activity(agy);
        h.plan(&ak, &[("Write HTML".into(), "done".into())])
            .unwrap();
        h.note_agent_output(
            agy,
            br#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"1","name":"Write","input":{"file_path":"ui.html"}}]}}"#,
        );
        h.note_agent_output(
            agy,
            br#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"1","content":"ok"}]}}"#,
        );
        h.record_turn_activity(h.room_info(&room.code).unwrap().id, agy, &t1);
    }
    h.attach(&ak, "ui.html", Some("design")).unwrap();
    let file_msg = h.messages(&room.code, 0).unwrap().pop().unwrap();
    assert_eq!(file_msg.task_id, Some(1));
    h.settle_task_turn(
        agy,
        Instant::now(),
        false,
        &t1,
        Some(("DONE ui.html", None)),
        None,
    )
    .unwrap();

    let view1 = &h.room_tasks(&room.code).unwrap()[0].tasks[0];
    assert_eq!(view1.tool_count, 1);
    assert_eq!(view1.steps.len(), 1);
    assert_eq!(view1.tools.len(), 1);
    assert_eq!(view1.tools[0].tool, "Write");

    // The 2 receipts depend on the #1+ file attached in the briefing.
    let brief2 = h.read(&ck).unwrap();
    assert!(
        brief2.contains("- Depends on #1 (Design): Design the UI"),
        "{brief2}"
    );
    assert!(brief2.contains("[Attachments: ui.html]"), "{brief2}");

    h.create_tasks(
        &ck,
        &[TaskSpec {
            ref_id: None,
            label: "Design".into(),
            provider: Some("claude".into()),
            title: "Assigned without label".into(),
            brief: None,
            after: None,
        }],
    )
    .unwrap();

    assert_eq!(
        h.room_tasks(&room.code).unwrap()[1].tasks[0].member_id,
        claude
    );

    // Over MAX_OPEN_TASKS was rejected.
    let many: Vec<TaskSpec> = (0..MAX_OPEN_TASKS)
        .map(|i| spec(None, "Planning", &format!("V{i}"), None))
        .collect();
    assert!(h.create_tasks(&ck, &many).is_err());
}

#[test]
fn dependent_task_receives_the_final_reply_of_its_dependency() {
    let proj = tempfile::tempdir().unwrap();
    let h = hub();
    let provider = |name: &str, master: bool, label: &str| NewRoomProvider {
        provider: name.into(),
        master,
        label_ids: vec![label_id(&h, label)],
        model: None,
        effort: None,
    };
    let room = h
        .create_labels_room(
            proj.path().to_str().unwrap(),
            &[
                provider("claude", true, "Code"),
                provider("antigravity", false, "Design"),
                provider("codex", false, "Design review"),
            ],
        )
        .unwrap();
    let ms = h.members(&room.code).unwrap();
    let id_of = |label: &str| ms.iter().find(|m| m.label == label).unwrap().id;
    let (claude, agy, codex) = (id_of("Claude"), id_of("Antigravity"), id_of("Codex"));
    let (bk, ak, ck) = (
        member_key(&h, claude),
        member_key(&h, agy),
        member_key(&h, codex),
    );
    // A (Antigravity) -> B (Claude); C (Codex) is independent.
    h.create_tasks(
        &bk,
        &[
            spec(Some("a"), "Design", "Research", None),
            spec(Some("b"), "Code", "Implement", Some(vec!["a"])),
            spec(None, "Design review", "Unrelated task", None),
        ],
    )
    .unwrap();
    h.dispatch_for_test(&room.code);
    let turn = h.turn_start(agy).unwrap();
    h.begin_task_turn(agy, &turn).unwrap();
    h.read(&ak).unwrap();
    h.read(&bk).unwrap();
    h.read(&ck).unwrap();
    let reply = format!(
        "DONE research complete.\n{}\nConclusion: see docs/research.md",
        "details ".repeat(40)
    );
    let msg = h.post_turn_reply(agy, &turn, &reply).unwrap().unwrap();
    h.settle_task_turn(
        agy,
        Instant::now(),
        false,
        &turn,
        Some((&reply, Some(msg))),
        None,
    )
    .unwrap();
    let dep_section = |brief: &str| brief[brief.find("- Depends on #1").unwrap()..].to_string();

    // The messages was in "messages": no repetition of content.
    let brief = h.read(&bk).unwrap();
    assert_eq!(
        brief.matches("Conclusion: see docs/research.md").count(),
        1,
        "{brief}"
    );
    let dep = dep_section(&brief);
    assert!(dep.contains(&format!("see #{msg} above")), "{dep}");
    assert!(!dep.contains("details"), "{dep}");

    // I've read: the dependent part has the answer, not the self-cut note.
    let brief = h.read(&bk).unwrap();
    let dep = dep_section(&brief);
    assert!(dep.contains(&format!("Result (#{msg}): {reply}")), "{dep}");
    assert_eq!(dep.matches("DONE research complete").count(), 1, "{dep}");
    assert!(!dep.contains(" — "), "{dep}");

    // Independence doesn't take away from A.
    let brief = h.read(&ck).unwrap();
    let brief_again = h.read(&ck).unwrap();
    assert!(
        brief.contains("Unrelated task") && !brief.contains("- Depends on"),
        "{brief}"
    );
    assert!(!brief_again.contains("docs/khao-sat.md"), "{brief_again}");

    // Note agent self-writing remains in print; message file sent afterwards does not replace the answer; too long is cut.
    h.update_task(&ak, 1, "done", None, Some("remember port 8080"))
        .unwrap();
    std::fs::write(proj.path().join("a.md"), "a").unwrap();
    h.attach(&ak, "a.md", None).unwrap();
    h.conn()
        .execute(
            "UPDATE messages SET task_id = 1 WHERE body = 'FILE a.md'",
            [],
        )
        .unwrap();
    h.conn()
        .execute(
            "UPDATE messages SET body = ?2 WHERE id = ?1",
            params![msg, "long ".repeat(4000)],
        )
        .unwrap();
    // Present the long result as unread again to exercise both briefing sections.
    h.conn()
        .execute(
            "UPDATE members SET read_upto_msg_id = ?2 WHERE id = ?1",
            params![claude, msg - 1],
        )
        .unwrap();
    let brief = h.read(&bk).unwrap();
    let (messages, _) = brief.split_once("## Your task").unwrap();
    let clipped = messages
        .lines()
        .find(|line| line.starts_with(&format!("#{msg} ")))
        .unwrap();
    assert!(clipped.ends_with(&format!("hub_history message_id={msg})")));
    let dep = dep_section(&brief);
    assert!(!dep.contains(&format!("see #{msg} above")), "{dep}");
    assert!(
        dep.contains(" — remember port 8080 [Attachments: a.md]"),
        "{dep}"
    );
    assert!(dep.contains(&format!("Result (#{msg}): long")), "{dep}");
    assert!(
        dep.contains(&format!("hub_history message_id={msg}")),
        "{dep}"
    );
    assert!(
        text::estimate_tokens(&dep) < 2300,
        "{}",
        text::estimate_tokens(&dep)
    );
}

fn chained_tasks(h: &Hub) -> (String, i64, String, String) {
    let (code, _claude, ck, agy, ak) = setup_room(h);
    h.create_tasks(
        &ck,
        &[
            spec(Some("a"), "Design", "Design", None),
            spec(Some("b"), "Code", "Implement", Some(vec!["a"])),
        ],
    )
    .unwrap();
    h.dispatch_for_test(&code);
    (code, agy, ak, ck)
}

fn chained_turn(h: &Hub) -> (String, i64, String, String, TurnStart) {
    let (code, agy, ak, ck) = chained_tasks(h);
    let turn = h.turn_start(agy).unwrap();
    h.begin_task_turn(agy, &turn).unwrap();
    h.read(&ak).unwrap();
    (code, agy, ak, ck, turn)
}

#[test]
fn user_chat_requires_explicit_completion_even_with_an_assignment_wake() {
    for complete_on_first_turn in [false, true] {
        let h = hub();
        let (code, worker, key, next) = chained_tasks(&h);
        for complete in [complete_on_first_turn, true] {
            h.post_user(&code, "@Antigravity Have you found the cause?")
                .unwrap();
            let turn = h.turn_start(worker).unwrap();
            assert!(turn.woken_by_user);
            assert_eq!(turn.exec_task_id, Some(1));
            h.begin_task_turn(worker, &turn).unwrap();
            h.read(&key).unwrap();
            let reply = if complete {
                h.update_task(&key, 1, "done", None, None).unwrap();
                "DONE design delivered"
            } else {
                "Still investigating"
            };
            let msg = h.post_turn_reply(worker, &turn, reply).unwrap().unwrap();
            assert_eq!(
                h.room_tasks(&code).unwrap()[0].tasks[1].state,
                "waiting_dep"
            );
            h.settle_task_turn(
                worker,
                Instant::now(),
                false,
                &turn,
                Some((reply, Some(msg))),
                None,
            )
            .unwrap();
            let result: Option<i64> = h
                .conn()
                .query_row("SELECT result_msg_id FROM tasks WHERE id=1", [], |r| {
                    r.get(0)
                })
                .unwrap();
            assert_eq!(result, complete.then_some(msg));
            if complete {
                assert_eq!(task_status(&h, 2), "queued");
                assert_eq!(
                    dependency_of(&h, &next)
                        .matches(&format!("Result (#{msg})"))
                        .count(),
                    1
                );
                break;
            }
            assert_eq!(task_status(&h, 1), "running");
            assert_eq!(
                h.room_tasks(&code).unwrap()[0].tasks[1].state,
                "waiting_dep"
            );
        }
    }
}

/// Partly depends on the context of the aftermath, after the new messages has been read.
fn dependency_of(h: &Hub, key: &str) -> String {
    h.read(key).unwrap();
    let brief = h.read(key).unwrap();
    brief[brief.find("- Depends on #1").unwrap()..].to_string()
}

#[test]
fn reply_to_the_user_is_still_the_result_of_the_task() {
    let h = hub();
    let (code, agy, ak, ck, turn) = chained_turn(&h);
    h.post_agent(&ak, "WIP working on the design", None)
        .unwrap();
    let ask = "ASK which color should I use?";
    let ask_id = h.post_turn_reply(agy, &turn, ask).unwrap();
    h.settle_task_turn(agy, Instant::now(), false, &turn, Some((ask, ask_id)), None)
        .unwrap();
    h.post_user(&code, "@Antigravity Use blue.").unwrap();
    let turn = h.turn_start(agy).unwrap();
    assert!(turn.woken_by_user);
    h.begin_task_turn(agy, &turn).unwrap();
    h.update_task(&ak, 1, "done", None, Some("Blue design"))
        .unwrap();
    let reply = "DONE final design is in docs/a.md";
    let msg = h.post_turn_reply(agy, &turn, reply).unwrap().unwrap();
    assert_eq!(h.messages(&code, 0).unwrap().last().unwrap().task_id, None);
    h.settle_task_turn(
        agy,
        Instant::now(),
        false,
        &turn,
        Some((reply, Some(msg))),
        None,
    )
    .unwrap();
    let dep = dependency_of(&h, &ck);
    assert!(dep.contains(&format!("Result (#{msg}): {reply}")), "{dep}");
}

#[test]
fn failed_turn_after_done_passes_no_progress_message_as_result() {
    let h = hub();
    let (_code, agy, ak, ck, turn) = chained_turn(&h);
    h.post_agent(&ak, "WIP working on the design", None)
        .unwrap();
    h.update_task(&ak, 1, "done", None, Some("draft finished"))
        .unwrap();
    h.settle_task_turn(agy, Instant::now(), false, &turn, None, Some("timed out"))
        .unwrap();
    let dep = dependency_of(&h, &ck);
    assert!(dep.contains("draft finished"), "{dep}");
    assert!(!dep.contains("Result"), "{dep}");
}

#[test]
fn mark_done_by_user_passes_no_progress_message_as_result() {
    let h = hub();
    let (_code, agy, ak, ck, turn) = chained_turn(&h);
    h.post_agent(&ak, "WIP working on the design", None)
        .unwrap();
    let reply = "DONE final design is in docs/a.md";
    let msg = h.post_turn_reply(agy, &turn, reply).unwrap();
    h.task_action(1, "done").unwrap();
    h.settle_task_turn(agy, Instant::now(), false, &turn, Some((reply, msg)), None)
        .unwrap();
    let dep = dependency_of(&h, &ck);
    assert!(!dep.contains("Result"), "{dep}");
}

#[test]
fn skipped_duplicate_reply_is_still_the_result() {
    let h = hub();
    let (code, agy, ak, ck, turn) = chained_turn(&h);
    let reply = "DONE final design is in docs/a.md";
    h.post_agent(&ak, reply, None).unwrap();
    let msg = h.messages(&code, 0).unwrap().last().unwrap().id;
    h.post_agent(&ak, "WIP clean up temporary files", None)
        .unwrap();
    let reused = h.post_turn_reply(agy, &turn, reply).unwrap();
    assert_eq!(reused, Some(msg));
    h.settle_task_turn(
        agy,
        Instant::now(),
        false,
        &turn,
        Some((reply, reused)),
        None,
    )
    .unwrap();
    let dep = dependency_of(&h, &ck);
    assert!(dep.contains(reply), "{dep}");
    assert!(!dep.contains("clean up temporary files"), "{dep}");
}

#[test]
fn note_survives_when_the_result_is_too_long_to_quote() {
    let h = hub();
    let (code, _claude, ck, _agy, ak) = setup_room(&h);
    let refs = ["a", "b", "c", "d", "e"];
    let mut specs: Vec<_> = refs
        .iter()
        .map(|r| spec(Some(r), "Design", "Design", None))
        .collect();
    specs.push(spec(None, "Code", "Implement", Some(refs.to_vec())));
    h.create_tasks(&ck, &specs).unwrap();
    for id in 1..=5 {
        h.post_agent(&ak, &format!("result {id}"), None).unwrap();
        let body = format!("summary {id} {}", "long ".repeat(4000));
        let conn = h.conn();
        let msg: i64 = conn
            .query_row("SELECT max(id) FROM messages", [], |r| r.get(0))
            .unwrap();
        conn.execute(
            "UPDATE messages SET body = ?2 WHERE id = ?1",
            params![msg, body],
        )
        .unwrap();
        conn.execute(
            "UPDATE tasks SET status = 'done', note = ?2, result_msg_id = ?3 WHERE id = ?1",
            params![id, format!("summary {id}"), msg],
        )
        .unwrap();
    }
    h.dispatch_for_test(&code);
    h.read(&ck).unwrap();
    let brief = h.read(&ck).unwrap();
    // The first four results are quoted; the fifth result is empty but summarized.
    let last = &brief[brief.find("- Depends on #5").unwrap()..];
    assert!(last.contains(" — summary 5"), "{last}");
    assert!(!last.contains("long long"), "{last}");
}

#[test]
fn question_is_not_kept_as_the_result() {
    let h = hub();
    let (_code, agy, _ak, ck, turn) = chained_turn(&h);
    let ask = "ASK which color should I use?";
    let msg = h.post_turn_reply(agy, &turn, ask).unwrap();
    h.settle_task_turn(agy, Instant::now(), false, &turn, Some((ask, msg)), None)
        .unwrap();
    h.task_action(1, "done").unwrap();
    let dep = dependency_of(&h, &ck);
    assert!(!dep.contains("Result"), "{dep}");
}

#[test]
fn question_or_blocker_after_explicit_done_is_not_kept_as_the_result() {
    for reply in [
        "ASK should I deploy a preview?",
        "BLOCKED no test environment",
    ] {
        let h = hub();
        let (_code, agy, ak, ck, turn) = chained_turn(&h);
        h.update_task(&ak, 1, "done", None, Some("Design complete"))
            .unwrap();
        let msg = h.post_turn_reply(agy, &turn, reply).unwrap();
        assert!(msg.is_some());
        h.settle_task_turn(agy, Instant::now(), false, &turn, Some((reply, msg)), None)
            .unwrap();
        assert_eq!(task_status(&h, 1), "done");
        assert_eq!(task_status(&h, 2), "queued");
        let dep = dependency_of(&h, &ck);
        assert!(dep.contains("Design complete"), "{dep}");
        assert!(!dep.contains("Result"), "{dep}");
    }
}

#[test]
fn dependent_task_waits_for_the_turn_that_marked_its_dependency_done() {
    let h = hub();
    let (_code, claude, ck, agy, ak) = setup_room(&h);
    h.create_tasks(
        &ck,
        &[
            spec(Some("a"), "Design", "Design", None),
            spec(Some("b"), "Code", "Implement", Some(vec!["a"])),
        ],
    )
    .unwrap();
    h.dispatch_for_test(&_code);
    let turn = h.turn_start(agy).unwrap();
    h.begin_task_turn(agy, &turn).unwrap();
    h.read(&ak).unwrap();
    h.post_agent(&ak, "WIP working on the design", None)
        .unwrap();
    h.update_task(&ak, 1, "done", None, None).unwrap();
    assert_eq!(task_status(&h, 2), "todo");
    let plans = h.room_tasks(&_code).unwrap();
    assert_eq!(plans[0].tasks[1].state, "waiting_dep");
    assert_eq!(plans[0].tasks[1].waiting_for.as_deref(), Some("Design"));

    // Another person's slip in the middle doesn't release dependence either.
    let other = h.turn_start(claude).unwrap();
    h.settle_task_turn(
        claude,
        Instant::now(),
        false,
        &other,
        Some(("ok", None)),
        None,
    )
    .unwrap();
    assert_eq!(task_status(&h, 2), "todo");

    // The final answer starts with "FILE" but no file is still the result.
    let reply = "FILE docs/a.md is the final design";
    let msg = h.post_turn_reply(agy, &turn, reply).unwrap().unwrap();
    h.settle_task_turn(
        agy,
        Instant::now(),
        false,
        &turn,
        Some((reply, Some(msg))),
        None,
    )
    .unwrap();
    assert_eq!(task_status(&h, 2), "queued");
    h.read(&ck).unwrap();
    let brief = h.read(&ck).unwrap();
    assert!(
        brief.contains(&format!("Result (#{msg}): {reply}")),
        "{brief}"
    );
}

#[test]
fn restart_releases_tasks_held_by_an_unfinished_turn() {
    let h = hub();
    let (code, _claude, ck, agy, ak) = setup_room(&h);
    h.create_tasks(
        &ck,
        &[
            spec(Some("a"), "Design", "Design", None),
            spec(Some("b"), "Code", "Implement", Some(vec!["a"])),
        ],
    )
    .unwrap();
    h.dispatch_for_test(&code);
    let turn = h.turn_start(agy).unwrap();
    h.begin_task_turn(agy, &turn).unwrap();
    h.update_task(&ak, 1, "done", None, None).unwrap();
    assert_eq!(task_status(&h, 2), "todo");

    // Hub restarted: the temporary panel is gone.
    h.conn()
        .execute("DELETE FROM temp.pending_results", [])
        .unwrap();
    h.reset_interrupted_tasks().unwrap();
    assert_eq!(task_status(&h, 2), "queued");
}
fn assert_task_row(
    h: &Hub,
    state: &str,
    wait: Option<&str>,
    note: Option<&str>,
    finished: bool,
    result: Option<i64>,
) {
    h.conn()
        .query_row(
            "SELECT status, waiting_on, note, finished_at, result_msg_id FROM tasks WHERE id=1",
            [],
            |row| {
                assert_eq!(row.get::<_, String>(0)?, state);
                assert_eq!(row.get::<_, Option<String>>(1)?.as_deref(), wait);
                assert_eq!(row.get::<_, Option<String>>(2)?.as_deref(), note);
                assert_eq!(row.get::<_, Option<i64>>(3)?.is_some(), finished);
                assert_eq!(row.get::<_, Option<i64>>(4)?, result);
                Ok(())
            },
        )
        .unwrap();
}

#[test]
fn completion_sources_preserve_distinct_results_and_release_dependencies() {
    for source in ["agent", "turn", "user"] {
        let h = hub();
        let (_, worker, key, master, turn) = chained_turn(&h);
        assert_task_row(&h, "running", None, None, false, None);
        let reply = "DONE new result";
        let msg = h.post_turn_reply(worker, &turn, reply).unwrap().unwrap();
        h.conn().execute("UPDATE tasks SET note='old', waiting_on='user', result_msg_id=(SELECT min(id) FROM messages) WHERE id=1", []).unwrap();
        let old: i64 = h
            .conn()
            .query_row("SELECT min(id) FROM messages", [], |r| r.get(0))
            .unwrap();
        assert_ne!(msg, old);
        if source == "agent" {
            h.update_task(&key, 1, "done", None, Some(" explicit "))
                .unwrap();
            h.update_task(&key, 1, "done", None, None).unwrap();
            assert_task_row(&h, "done", None, Some("explicit"), true, Some(old));
            assert_eq!(task_status(&h, 2), "todo");
            assert_eq!(count_rows(&h, "temp.pending_results"), 1);
        } else if source == "user" {
            h.task_action(1, "done").unwrap();
            assert_task_row(&h, "done", None, Some("old"), true, Some(old));
            assert_eq!(task_status(&h, 2), "queued");
        }
        h.settle_task_turn(
            worker,
            Instant::now(),
            false,
            &turn,
            Some((reply, Some(msg))),
            None,
        )
        .unwrap();
        let (note, result) = match source {
            "agent" => ("explicit", msg),
            "user" => ("old", old),
            _ => (reply, msg),
        };
        assert_task_row(&h, "done", None, Some(note), true, Some(result));
        assert_eq!(task_status(&h, 2), "queued");
        assert!(h.has_wake(h.member(&master).unwrap().id).unwrap());
        assert_eq!(count_rows(&h, "temp.pending_results"), 0);
        assert_eq!(
            h.task_action(1, "cancel").unwrap_err().to_string(),
            "Task #1 already has status done"
        );
        h.update_task(&master, 1, "cancelled", None, None).unwrap();
        assert_task_row(&h, "cancelled", None, Some(note), true, Some(result));
        assert_eq!(task_status(&h, 2), "cancelled");
        assert_eq!(
            h.task_action(1, "done").unwrap_err().to_string(),
            "Task #1 was cancelled"
        );
        assert_eq!(
            h.update_task(&key, 1, "done", None, None)
                .unwrap_err()
                .to_string(),
            "Task #1 was cancelled"
        );
    }
}

#[test]
fn retry_failure_and_recovery_preserve_their_column_effects() {
    let h = hub();
    let (_, worker, key, _, turn) = chained_turn(&h);
    h.settle_task_turn(
        worker,
        Instant::now(),
        false,
        &turn,
        Some((" ", None)),
        None,
    )
    .unwrap();
    assert_task_row(&h, "failed", None, Some("Empty response"), false, None);
    h.task_action(1, "retry").unwrap();
    assert_task_row(&h, "queued", None, None, false, None);
    let retry: String = h
        .conn()
        .query_row(
            "SELECT body FROM messages WHERE task_id=1 ORDER BY id DESC LIMIT 1",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(retry, "Retrying task #1 for @Antigravity (Design): Design");
    assert!(h.has_wake(worker).unwrap());
    // A queued task has no turn yet, so waiting on it would hide it from dispatch.
    assert!(
        h.update_task(&key, 1, "waiting", Some("provider"), Some("review"))
            .unwrap_err()
            .to_string()
            .contains("has not started")
    );
    assert_task_row(&h, "queued", None, None, false, None);
    let turn = h.turn_start(worker).unwrap();
    h.begin_task_turn(worker, &turn).unwrap();
    h.update_task(&key, 1, "waiting", Some("provider"), Some("review"))
        .unwrap();
    assert_task_row(&h, "running", Some("provider"), Some("review"), false, None);
    // Nothing was interrupted: the task waits for another provider.
    assert_eq!(h.reset_interrupted_tasks().unwrap(), 0);
    assert_task_row(&h, "running", Some("provider"), Some("review"), false, None);
    h.update_task(&key, 1, "blocked", None, None).unwrap();
    assert_task_row(&h, "blocked", None, Some("review"), false, None);
    h.task_action(1, "retry").unwrap();
    assert_task_row(&h, "queued", None, None, false, None);
    h.task_action(1, "cancel").unwrap();
    assert_task_row(&h, "cancelled", None, None, true, None);
    assert_eq!(
        h.task_action(1, "cancel").unwrap_err().to_string(),
        "Task #1 already has status cancelled"
    );
}

#[test]
fn prepare_tasks_preserves_validation_order_exact_errors_and_leaves_db_untouched() {
    let h = hub();
    let (_code, _, ck, _, _) = setup_room(&h);
    let before = db_counts(&h);

    // Pass 1 (title/ref/label/provider across all tasks) runs before Pass 2 (dependencies).
    assert_eq!(
        err_of(
            &h,
            &ck,
            &[
                spec(Some("a"), "Code", "Valid", Some(vec!["missing"])),
                spec(Some("b"), "UnknownLabel", "   ", None),
            ],
        ),
        "A task must have a title"
    );

    // Within Pass 1: duplicate ref is reported before unknown label on the same task.
    assert_eq!(
        err_of(
            &h,
            &ck,
            &[
                spec(Some("dup"), "Code", "First", None),
                spec(Some("dup"), "NoSuchLabel", "Second", None),
            ],
        ),
        "Duplicate task reference \"dup\""
    );

    // Unknown label is reported before inactive provider on the same task.
    assert_eq!(
        err_of(
            &h,
            &ck,
            &[TaskSpec {
                ref_id: None,
                label: "NoSuchLabel".into(),
                provider: Some("codex".into()),
                title: "Bad label".into(),
                brief: None,
                after: None,
            }],
        ),
        "Unknown label \"NoSuchLabel\""
    );

    // Explicit provider not in the room fails with the exact active-member error.
    assert_eq!(
        err_of(
            &h,
            &ck,
            &[TaskSpec {
                ref_id: None,
                label: "Code".into(),
                provider: Some("codex".into()),
                title: "Needs codex".into(),
                brief: None,
                after: None,
            }],
        ),
        "codex is not an active member of this room"
    );

    assert_eq!(db_counts(&h), before);
}

#[test]
fn room_tasks_orders_plans_tasks_and_multiple_incomplete_dependencies() {
    let h = hub();
    let (code, claude, ck, _agy, _ak) = setup_room(&h);

    // Plan 1: task #3 depends on both #1 (Planning) and #2 (Design), listed in reverse order.
    h.create_tasks(
        &ck,
        &[
            spec(Some("p"), "Planning", "Plan work", None),
            spec(Some("d"), "Design", "Design UI", None),
            spec(Some("c"), "Code", "Build", Some(vec!["d", "p"])),
        ],
    )
    .unwrap();
    // Plan 2: single task to verify ascending plan order.
    h.create_tasks(&ck, &[spec(None, "Code", "Follow-up", None)])
        .unwrap();

    let plans = h.room_tasks(&code).unwrap();
    assert_eq!(plans.len(), 2);
    assert!(plans[0].id < plans[1].id);
    assert_eq!(
        plans[0].tasks.iter().map(|t| t.id).collect::<Vec<_>>(),
        vec![1, 2, 3]
    );
    assert_eq!(plans[0].tasks[2].state, "waiting_dep");
    // Dependencies are ordered by dep.id ascending ("Planning" #1 before "Design" #2).
    assert_eq!(
        plans[0].tasks[2].waiting_for.as_deref(),
        Some("Planning, Design")
    );

    // Marking task #1 done in-turn leaves it in temp.pending_results until settlement,
    // so room_tasks still treats it as an incomplete dependency.
    let turn = h.turn_start(claude).unwrap();
    h.begin_task_turn(claude, &turn).unwrap();
    h.update_task(&ck, 1, "done", None, Some("Plan ready"))
        .unwrap();
    let during_turn = h.room_tasks(&code).unwrap();
    assert_eq!(
        during_turn[0].tasks[2].waiting_for.as_deref(),
        Some("Planning, Design")
    );

    // After settling the turn, temp.pending_results is cleared and only Design remains.
    h.settle_task_turn(
        claude,
        Instant::now(),
        false,
        &turn,
        Some(("DONE Plan ready", None)),
        None,
    )
    .unwrap();
    let after_settle = h.room_tasks(&code).unwrap();
    assert_eq!(after_settle[0].tasks[2].state, "waiting_dep");
    assert_eq!(
        after_settle[0].tasks[2].waiting_for.as_deref(),
        Some("Design")
    );
}

#[test]
fn settle_task_turn_consumes_marker_on_non_labels_return_and_deduplicates_requeue_wake() {
    let h = hub();
    // Non-labels room: early return must still consume task_updated_in_turn.
    let roles_room = h.create_room("", "Roles", None, "review").unwrap();
    let (roles_member, _) = h.add_test_member(&roles_room.code, "claude_code").unwrap();
    h.task_updated_in_turn
        .lock()
        .unwrap()
        .insert(roles_member, [99].into());
    let roles_turn = h.turn_start(roles_member).unwrap();
    h.settle_task_turn(
        roles_member,
        Instant::now(),
        false,
        &roles_turn,
        Some(("Done", None)),
        None,
    )
    .unwrap();
    assert!(
        !h.task_updated_in_turn
            .lock()
            .unwrap()
            .contains_key(&roles_member)
    );

    // Requeue in a labels room: adds one "Resuming task" event when no pending assignment
    // exists, and does not duplicate it when temp.pending_assignments already holds the task.
    let h = hub();
    let (_, worker, _, _, turn) = chained_turn(&h);
    let resume_count = || -> i64 {
        h.conn()
            .query_row(
                "SELECT count(*) FROM messages WHERE task_id = 1 AND body LIKE 'Resuming task #1%'",
                [],
                |r| r.get(0),
            )
            .unwrap()
    };
    assert_eq!(resume_count(), 0);
    h.settle_task_turn(worker, Instant::now(), true, &turn, None, None)
        .unwrap();
    assert_eq!(task_status(&h, 1), "queued");
    assert_eq!(resume_count(), 1);

    // Start the task again while its resume assignment is still undelivered in inbox
    // (so temp.pending_assignments already contains task #1), then cancel again.
    h.begin_task_turn(worker, &turn).unwrap();
    h.settle_task_turn(worker, Instant::now(), true, &turn, None, None)
        .unwrap();
    assert_eq!(task_status(&h, 1), "queued");
    assert_eq!(resume_count(), 1);
}

#[test]
fn assignment_prefers_available_label_holders_and_balances_a_batch() {
    let h = hub();
    let (room, master, key, worker, _) = setup_room_with_worker(&h, "codex");
    h.update_member_labels(worker, &[label_id(&h, "Code")], None, None)
        .unwrap();
    let tasks = [
        spec(None, "Code", "First", None),
        spec(None, "Code", "Second", None),
    ];
    h.create_tasks(&key, &tasks).unwrap();
    assert_eq!(task_members(&h), vec![worker, master]);
    h.conn()
        .execute(
            "UPDATE members SET quota_until = unixepoch() + 3600 WHERE id = ?1",
            [worker],
        )
        .unwrap();
    h.create_tasks(&key, &[spec(None, "Code", "Third", None)])
        .unwrap();
    assert_eq!(task_members(&h), vec![worker, master, master]);
    h.dispatch_for_test(&room);
    assert_eq!(task_members(&h), vec![master, master, master]);
    assert_eq!(task_status(&h, 1), "queued");
    assert_eq!(task_status(&h, 2), "todo");
}

fn task_members(h: &Hub) -> Vec<i64> {
    h.conn()
        .prepare("SELECT member_id FROM tasks ORDER BY id")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

#[test]
fn review_prefers_a_different_author_even_for_forward_dependencies() {
    let h = hub();
    let (_, master, key, worker, _) = setup_room_with_worker(&h, "codex");
    let review = label_id(&h, "Code review");
    h.update_member_labels(master, &[review], None, None)
        .unwrap();
    h.update_member_labels(worker, &[review], None, None)
        .unwrap();
    h.create_tasks(
        &key,
        &[
            spec(None, "Code review", "Review", Some(vec!["code"])),
            TaskSpec {
                provider: Some("claude".into()),
                ..spec(None, "Code", "Other work", None)
            },
            TaskSpec {
                provider: Some("codex".into()),
                ..spec(Some("code"), "Code", "Implement", None)
            },
        ],
    )
    .unwrap();
    assert_eq!(task_members(&h), vec![master, master, worker]);
}

#[test]
fn pinned_task_moves_only_on_quota_and_dispatched_task_stays_put() {
    let h = hub();
    let (room, master, key, worker, _) = setup_room_with_worker(&h, "codex");
    h.update_member_labels(worker, &[label_id(&h, "Code")], None, None)
        .unwrap();
    let task = |title| TaskSpec {
        provider: Some("codex".into()),
        ..spec(None, "Code", title, None)
    };
    h.create_tasks(&key, &[task("Already dispatched"), task("Pinned")])
        .unwrap();
    h.dispatch_for_test(&room);
    assert_eq!(task_members(&h), vec![worker, worker]);
    assert_eq!(task_status(&h, 1), "queued");
    assert_eq!(task_status(&h, 2), "todo");
    h.conn()
        .execute(
            "UPDATE members SET quota_until = unixepoch() + 3600 WHERE id = ?1",
            [worker],
        )
        .unwrap();
    h.dispatch_for_test(&room);
    h.dispatch_for_test(&room);
    assert_eq!(task_members(&h), vec![worker, master]);
    assert_eq!(task_status(&h, 1), "queued");
    assert_eq!(task_status(&h, 2), "queued");
    assert!(
        crate::agents::admit_agent_turn(
            &h,
            &mut crate::agents::RunningTurns::new(),
            worker,
            &tokio_util::sync::CancellationToken::new(),
        )
        .unwrap()
        .is_none()
    );
    let events = h.messages(&room, 0).unwrap();
    assert_eq!(
        events
            .iter()
            .filter(|event| event.body.contains("Task #2 moved from @Codex to @Claude"))
            .count(),
        1
    );
}

#[test]
fn pending_task_waits_for_quota_and_dispatches_at_expiry() {
    let h = hub();
    let (room, _, key, worker, _) = setup_room_with_worker(&h, "codex");
    h.create_tasks(&key, &[spec(None, "Design", "Wait for reset", None)])
        .unwrap();
    h.conn()
        .execute(
            "UPDATE members SET quota_until = unixepoch() + 3600 WHERE id = ?1",
            [worker],
        )
        .unwrap();
    h.dispatch_for_test(&room);
    assert_eq!(task_status(&h, 1), "todo");
    assert_stages(&h, 1, &[("plan", None), ("wait", Some("quota"))]);
    h.conn()
        .execute(
            "UPDATE members SET quota_until = unixepoch() - 1 WHERE id = ?1",
            [worker],
        )
        .unwrap();
    h.dispatch_expired_quotas().unwrap();
    assert_eq!(task_status(&h, 1), "queued");
    assert_eq!(task_members(&h), vec![worker]);
}

fn begin_assigned_task(h: &Hub, member: i64, task: i64) -> TurnStart {
    let turn = h.turn_start(member).unwrap();
    assert_eq!(turn.exec_task_id, Some(task));
    h.begin_task_turn(member, &turn).unwrap();
    turn
}

fn exhaust_task_quota(h: &Hub, member: i64, task: i64, error: &str) {
    let turn = begin_assigned_task(h, member, task);
    h.settle_task_turn(member, Instant::now(), false, &turn, None, Some(error))
        .unwrap();
}

#[test]
fn master_task_and_role_both_move() {
    let h = hub();
    let (room, master, master_key, worker, _) = setup_room_with_worker(&h, "codex");
    let mut task = spec(None, "Planning", "Start work", None);
    task.provider = Some("claude".into());
    h.create_tasks(&master_key, &[task]).unwrap();
    h.dispatch_for_test(&room);
    let turn = begin_assigned_task(&h, master, 1);
    let limit = Some("Quota exceeded. Resets in 1 hour");

    h.finish_turn_since(master, Instant::now(), false, limit.map(str::to_owned))
        .unwrap();
    h.settle_task_turn(master, Instant::now(), false, &turn, None, limit)
        .unwrap();

    let new_master: i64 = h
        .conn()
        .query_row(
            "SELECT master_member_id FROM rooms WHERE code = ?1",
            [&room],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(new_master, worker);
    assert_eq!(task_members(&h), vec![worker]);
    assert_eq!(task_status(&h, 1), "queued");
}

fn finish_assigned_task(h: &Hub, member: i64, task: i64) {
    let turn = begin_assigned_task(h, member, task);
    h.settle_task_turn(
        member,
        Instant::now(),
        false,
        &turn,
        Some(("DONE", None)),
        None,
    )
    .unwrap();
}

#[test]
fn running_pinned_task_hands_off_on_quota_even_after_reading_the_assignment() {
    for read_assignment in [false, true] {
        let h = hub();
        let (room, master, master_key, worker, worker_key) = setup_room_with_worker(&h, "codex");
        let mut task = spec(Some("work"), "Design", "Start work", None);
        task.provider = Some("codex".into());
        h.create_tasks(
            &master_key,
            &[
                task,
                spec(None, "Planning", "Follow-up", Some(vec!["work"])),
            ],
        )
        .unwrap();
        h.dispatch_for_test(&room);
        let previous = begin_assigned_task(&h, worker, 1);
        if read_assignment {
            h.read(&worker_key).unwrap();
        }
        h.conn()
            .execute(
                "INSERT INTO permission_requests(room_id, member_id, provider, task_id)
             SELECT id, ?2, 'codex', 1 FROM rooms WHERE code = ?1",
                params![room, worker],
            )
            .unwrap();

        h.settle_task_turn(
            worker,
            Instant::now(),
            false,
            &previous,
            None,
            Some("Quota exceeded. Resets in 1 hour"),
        )
        .unwrap();

        assert_eq!(task_members(&h), vec![master, master]);
        assert_eq!(task_status(&h, 1), "queued");
        assert_eq!(task_status(&h, 2), "todo");
        assert_eq!(h.turn_start(worker).unwrap().exec_task_id, None);
        assert!(!h.has_wake(worker).unwrap());
        assert!(!has_pending_for_task(&h.conn(), 1).unwrap());
        let messages = h.messages(&room, 0).unwrap();
        assert!(
            messages
                .iter()
                .any(|msg| msg.body.contains("Task #1 moved from @Codex to @Claude"))
        );
        let incoming = begin_assigned_task(&h, master, 1);
        let context = h.read(&master_key).unwrap();
        assert!(context.contains("Continue the unfinished work from @Codex"));
        assert!(context.contains("git status") && context.contains("git diff"));
        assert!(context.contains("Details for Start work"));
        h.settle_task_turn(
            master,
            Instant::now(),
            false,
            &incoming,
            Some(("DONE", None)),
            None,
        )
        .unwrap();
        assert_eq!(task_status(&h, 1), "done");
        assert_eq!(task_status(&h, 2), "queued");
        assert_eq!(h.turn_start(master).unwrap().exec_task_id, Some(2));
    }
}

#[test]
fn quota_handoff_waits_for_a_busy_replacement_to_finish() {
    let h = hub();
    let (room, master, key, worker, _) = setup_room_with_worker(&h, "codex");
    h.update_member_labels(master, &[label_id(&h, "Design")], None, None)
        .unwrap();
    let mut busy = spec(None, "Design", "Occupy replacement", None);
    busy.provider = Some("claude".into());
    let mut job = spec(None, "Design", "Transfer on quota", None);
    job.provider = Some("codex".into());
    h.create_tasks(&key, &[busy, job]).unwrap();
    h.dispatch_for_test(&room);
    exhaust_task_quota(&h, worker, 2, "Quota exceeded");
    assert_eq!(task_status(&h, 2), "todo");
    assert_eq!(h.turn_start(worker).unwrap().exec_task_id, None);

    finish_assigned_task(&h, master, 1);

    assert_eq!(task_members(&h), vec![master, master]);
    assert_eq!(task_status(&h, 2), "queued");
    assert_eq!(h.turn_start(master).unwrap().exec_task_id, Some(2));
}

#[test]
fn quota_handoff_without_an_available_replacement_dispatches_at_reset() {
    for other_member in ["unavailable", "out of quota"] {
        let h = hub();
        let (room, master, worker, worker_key) = assigned_worker(&h, "Design");
        h.conn()
            .execute(
                "UPDATE members
                 SET status = CASE WHEN ?2 = 'unavailable' THEN 'removed' ELSE status END,
                     quota_until = unixepoch() + 7200
                 WHERE id = ?1",
                params![master, other_member],
            )
            .unwrap();
        let turn = begin_assigned_task(&h, worker, 1);
        h.read(&worker_key).unwrap();
        h.settle_task_turn(
            worker,
            Instant::now(),
            false,
            &turn,
            None,
            Some("Quota exceeded. Resets in 1 hour"),
        )
        .unwrap();
        assert_eq!(task_status(&h, 1), "todo");
        h.conn()
            .execute(
                "UPDATE members SET quota_until = unixepoch() - 1 WHERE id = ?1",
                [worker],
            )
            .unwrap();
        h.dispatch_expired_quotas().unwrap();

        assert_eq!(task_members(&h), vec![worker]);
        assert_eq!(task_status(&h, 1), "queued");
        assert_eq!(h.turn_start(worker).unwrap().exec_task_id, Some(1));
        assert!(
            h.messages(&room, 0)
                .unwrap()
                .iter()
                .all(|msg| !msg.body.contains("moved from"))
        );
    }
}

#[test]
fn unknown_quota_reset_does_not_cycle_between_assignees() {
    let h = hub();
    let (room, master, worker, _) = assigned_worker(&h, "Design");
    exhaust_task_quota(&h, worker, 1, "Quota exceeded");
    assert_eq!(task_members(&h), vec![master]);
    exhaust_task_quota(&h, master, 1, "Quota exceeded");
    assert_eq!(h.turn_start(master).unwrap().exec_task_id, Some(1));
    exhaust_task_quota(&h, master, 1, "Quota exceeded");

    h.dispatch_for_test(&room);
    assert_eq!(task_members(&h), vec![master]);
    assert_eq!(task_status(&h, 1), "todo");
    assert_eq!(h.turn_start(master).unwrap().exec_task_id, None);
    assert_eq!(h.turn_start(worker).unwrap().exec_task_id, None);
    h.resume_agent(master).unwrap();
    assert_eq!(h.turn_start(master).unwrap().exec_task_id, Some(1));

    // A newly launched provider can also pick up an exhausted task.
    exhaust_task_quota(&h, master, 1, "Quota exceeded");
    exhaust_task_quota(&h, master, 1, "Quota exceeded");
    assert_eq!(task_status(&h, 1), "todo");
    let replacement = h
        .launch_labels_agent(
            &room,
            crate::agents::Provider::Antigravity,
            &[label_id(&h, "Design")],
            None,
            None,
        )
        .unwrap();
    assert_eq!(task_members(&h), vec![replacement]);
    assert_eq!(h.turn_start(replacement).unwrap().exec_task_id, Some(1));
}

#[test]
fn quota_handoff_prefers_a_reviewer_who_did_not_author_the_dependency() {
    let h = hub();
    let (room, master, key, worker, _) = setup_room_with_worker(&h, "codex");
    let review = label_id(&h, "Code review");
    h.update_member_labels(master, &[review], None, None)
        .unwrap();
    h.update_member_labels(worker, &[review], None, None)
        .unwrap();
    let other = h
        .launch_labels_agent(
            &room,
            crate::agents::Provider::Antigravity,
            &[review],
            None,
            None,
        )
        .unwrap();
    let mut author = spec(Some("code"), "Code", "Implement", None);
    author.provider = Some("antigravity".into());
    let mut job = spec(None, "Code review", "Review", Some(vec!["code"]));
    job.provider = Some("codex".into());
    h.create_tasks(&key, &[author, job]).unwrap();
    h.dispatch_for_test(&room);
    finish_assigned_task(&h, other, 1);

    exhaust_task_quota(&h, worker, 2, "Quota exceeded");

    assert_eq!(task_members(&h), vec![other, master]);
    assert_eq!(h.turn_start(master).unwrap().exec_task_id, Some(2));
}

#[test]
fn manual_agent_recovery_clears_quota_and_dispatches_waiting_tasks() {
    for recover in [Hub::resume_agent, Hub::restart_agent] {
        let h = hub();
        let (room, _, key, worker, _) = setup_room_with_worker(&h, "codex");
        h.create_tasks(&key, &[spec(None, "Design", "Wait for reset", None)])
            .unwrap();
        h.conn()
            .execute(
                "UPDATE members SET quota_until = unixepoch() + 3600 WHERE id = ?1",
                [worker],
            )
            .unwrap();
        h.dispatch_for_test(&room);
        assert_eq!(task_status(&h, 1), "todo");

        recover(&h, worker).unwrap();

        let quota_until: Option<i64> = h
            .conn()
            .query_row(
                "SELECT quota_until FROM members WHERE id = ?1",
                [worker],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(quota_until, None);
        assert_eq!(task_status(&h, 1), "queued");
        assert_eq!(task_members(&h), vec![worker]);
    }
}

#[test]
fn provider_quota_failures_persist_only_a_reported_future_reset() {
    for (provider, message, resets) in [
        (
            "codex",
            "Usage limit reached. Try again in 3600 seconds.",
            true,
        ),
        (
            "claude",
            "Claude could not run: You've hit your 5-hour limit · resets 12:20am (Asia/Saigon) · out of usage credits",
            true,
        ),
        (
            "antigravity",
            "Individual quota reached. Resets in 26h",
            true,
        ),
        ("codex", "Quota exceeded", false),
        ("codex", "Timed out. Try again in 3600 seconds.", false),
    ] {
        let h = hub();
        let (_, master, _, worker, _) = if provider == "claude" {
            setup_room_with_worker(&h, "codex")
        } else {
            setup_room_with_worker(&h, provider)
        };
        let member = if provider == "claude" { master } else { worker };
        let turn = h.turn_start(member).unwrap();
        h.settle_task_turn(member, Instant::now(), false, &turn, None, Some(message))
            .unwrap();
        let future: bool = h
            .conn()
            .query_row(
                "SELECT COALESCE(quota_until > unixepoch(), 0) FROM members WHERE id = ?1",
                [member],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(future, resets, "{provider}: {message}");
    }
}

#[test]
fn automatic_todo_moves_to_an_idle_label_holder_when_its_assignee_is_busy() {
    let h = hub();
    let (room, master, key, worker, _) = setup_room_with_worker(&h, "codex");
    h.create_tasks(
        &key,
        &[
            spec(None, "Design", "First", None),
            spec(None, "Design", "Second", None),
        ],
    )
    .unwrap();
    h.dispatch_for_test(&room);
    assert_eq!(task_members(&h), vec![worker, worker]);
    assert_eq!(task_status(&h, 1), "queued");
    assert_eq!(task_status(&h, 2), "todo");
    h.update_member_labels(master, &[label_id(&h, "Design")], None, None)
        .unwrap();
    assert_eq!(task_members(&h), vec![worker, master]);
    assert_eq!(task_status(&h, 2), "queued");
}

#[test]
fn quota_wait_without_a_replacement_is_reported_once() {
    for (error, expected) in [
        (
            "Quota exceeded. Resets in 1 hour",
            "runs again when the quota of @Codex resets",
        ),
        ("Quota exceeded", "reset time of @Codex is unknown"),
    ] {
        let h = hub();
        let (room, master, worker, _) = assigned_worker(&h, "Design");
        h.conn()
            .execute(
                "UPDATE members SET status = 'removed' WHERE id = ?1",
                [master],
            )
            .unwrap();
        let assignment = h
            .messages(&room, 0)
            .unwrap()
            .into_iter()
            .find(|msg| msg.task_id == Some(1))
            .unwrap();
        assert!(
            assignment.body.starts_with("Task #1 for @Codex (Design):"),
            "{}",
            assignment.body
        );
        exhaust_task_quota(&h, worker, 1, error);
        // Without a known reset the Hub retries once before it gives up.
        if !error.contains("Resets") {
            exhaust_task_quota(&h, worker, 1, error);
        }
        h.dispatch_for_test(&room);
        h.dispatch_for_test(&room);

        let notices: Vec<_> = h
            .messages(&room, 0)
            .unwrap()
            .into_iter()
            .filter(|msg| msg.body.starts_with("Task #1 is waiting for quota:"))
            .collect();
        assert_eq!(notices.len(), 1, "{error}");
        assert!(notices[0].body.contains(expected), "{}", notices[0].body);
        assert_eq!(task_status(&h, 1), "todo");
    }
}

#[test]
fn quota_wait_deduplicates_for_both_new_and_legacy_assignment_messages() {
    for legacy_text in [false, true] {
        let h = hub();
        let (room, master, worker, _) = assigned_worker(&h, "Design");
        h.conn()
            .execute(
                "UPDATE members SET status = 'removed' WHERE id = ?1",
                [master],
            )
            .unwrap();
        if legacy_text {
            h.conn()
                .execute(
                    "UPDATE messages SET body = 'Task #1 cho @Codex (Design): Work'
                     WHERE task_id = 1 AND kind = 'event'",
                    [],
                )
                .unwrap();
        }
        exhaust_task_quota(&h, worker, 1, "Quota exceeded. Resets in 1 hour");
        h.dispatch_for_test(&room);
        h.dispatch_for_test(&room);

        let count_notices = || {
            h.messages(&room, 0)
                .unwrap()
                .into_iter()
                .filter(|msg| msg.body.starts_with("Task #1 is waiting for quota:"))
                .count()
        };
        assert_eq!(count_notices(), 1, "legacy_text={legacy_text}");

        // A new assignment event resets deduplication so a later quota wait notifies once again.
        let room_id: i64 = h
            .conn()
            .query_row("SELECT id FROM rooms WHERE code = ?1", [&room], |r| {
                r.get(0)
            })
            .unwrap();
        h.conn()
            .execute(
                "INSERT INTO messages(room_id, kind, body, task_id) VALUES (?1, 'event', ?2, 1)",
                params![
                    room_id,
                    if legacy_text {
                        "Task #1 cho @Codex (Design): Retry"
                    } else {
                        "Task #1 for @Codex (Design): Retry"
                    }
                ],
            )
            .unwrap();
        h.dispatch_for_test(&room);
        h.dispatch_for_test(&room);
        assert_eq!(count_notices(), 2, "legacy_text={legacy_text}");
    }
}

pub(crate) fn harness_profile(steps: serde_json::Value) -> crate::harness::HarnessProfile {
    serde_json::from_value(serde_json::json!({"id": "test", "version": 1, "steps": steps})).unwrap()
}

#[test]
fn harness_waiting_completion_keeps_its_snapshot_and_releases_on_peer_completion() {
    use serde_json::json;
    let h = hub();
    let (code, _, master, _, worker) = setup_room(&h);
    let steps = json!([
        {"id": "peer", "label": "Planning", "instructions": "Peer work"},
        {"id": "work", "label": "Design", "instructions": "Requested work", "gates": [
            {"id": "mock-check", "params": {"mode": "step", "step": "peer"}}
        ]},
        {"id": "next", "label": "Design", "instructions": "Dependent work", "after": ["work"]}
    ]);
    h.create_profile_tasks(&master, &harness_profile(steps.clone()))
        .unwrap();
    let mut changed = steps;
    changed[1]["gates"][0]["params"]["mode"] = json!("reject");
    h.create_profile_tasks(&master, &harness_profile(changed))
        .unwrap();
    let plans = h.room_tasks(&code).unwrap();
    let peer = plans[0].tasks[0].id;
    let work = plans[0].tasks[1].id;
    let next = plans[0].tasks[2].id;
    let later = plans[1].tasks[1].id;
    assert!(
        h.update_task(&worker, work, "done", None, Some("original result"))
            .unwrap()
            .contains("waiting on user")
    );
    assert_eq!(
        h.room_tasks(&code).unwrap()[0].tasks[2].state,
        "waiting_dep"
    );
    h.update_task(&master, peer, "done", None, None).unwrap();
    let plans = h.room_tasks(&code).unwrap();
    assert_eq!(plans[0].tasks[1].state, "done");
    assert_eq!(plans[0].tasks[1].note.as_deref(), Some("original result"));
    assert_eq!(plans[0].tasks[2].id, next);
    assert_eq!(plans[0].tasks[2].state, "queued");
    assert!(
        h.update_task(&worker, later, "done", None, None)
            .unwrap()
            .contains("blocked")
    );
}

#[test]
fn harness_timeout_failure_logs_room_and_task_without_error_text() {
    crate::keep_debug_callsites_enabled();
    let h = hub();
    let (code, _, master, _, worker) = setup_room(&h);
    let profile = harness_profile(serde_json::json!([{
        "id": "work", "label": "Design", "instructions": "Do work",
        "gates": [{"id": "mock-check", "params": {"mode": "user"}}]
    }]));
    h.create_profile_tasks(&master, &profile).unwrap();
    let room = h.room_info(&code).unwrap().id;
    let task = h.room_tasks(&code).unwrap()[0].tasks[0].id;
    h.update_task(&worker, task, "done", None, None).unwrap();
    h.conn()
        .execute_batch(
            "CREATE TEMP TRIGGER reject_gate_recheck BEFORE INSERT ON task_gate_state
             BEGIN SELECT RAISE(ABORT, 'private gate error payload'); END;",
        )
        .unwrap();

    let capture = tempfile::NamedTempFile::new().unwrap();
    let subscriber = tracing_subscriber::fmt()
        .with_ansi(false)
        .with_max_level(tracing::Level::WARN)
        .with_writer(capture.reopen().unwrap())
        .finish();
    tracing::subscriber::with_default(subscriber, || {
        gate_timeouts::check_waiting_rooms(&h).unwrap();
    });

    let log = std::fs::read_to_string(capture.path()).unwrap();
    let warning = log
        .lines()
        .find(|line| line.contains("Could not recheck task harness gates"))
        .expect("task gate warning");
    for field in [
        "WARN".to_owned(),
        format!("room={room}"),
        format!("task={task}"),
    ] {
        assert!(warning.contains(&field), "missing {field} in {warning}");
    }
    assert!(!log.contains("private gate error payload"));
    assert_eq!(h.room_tasks(&code).unwrap()[0].tasks[0].state, "needs_user");
}

#[test]
fn harness_pending_completion_keeps_the_settled_turn_reply() {
    let h = hub();
    let (code, _, master, member, worker) = setup_room(&h);
    let profile = harness_profile(serde_json::json!([{
        "id": "work", "label": "Design", "instructions": "Do work",
        "gates": [{"id": "mock-check", "params": {"mode": "user"}}]
    }]));
    h.create_profile_tasks(&master, &profile).unwrap();
    h.dispatch_for_test(&code);
    let turn = h.turn_start(member).unwrap();
    h.begin_task_turn(member, &turn).unwrap();
    let task = h.room_tasks(&code).unwrap()[0].tasks[0].id;
    h.update_task(&worker, task, "done", None, Some("Completion note"))
        .unwrap();
    let reply = "DONE work finished";
    let message = h.post_turn_reply(member, &turn, reply).unwrap().unwrap();
    h.settle_task_turn(
        member,
        Instant::now(),
        false,
        &turn,
        Some((reply, Some(message))),
        None,
    )
    .unwrap();

    let pending = crate::harness::pending_completion(&h.conn(), task)
        .unwrap()
        .unwrap();
    assert_eq!(pending.result, Some(message));
    assert_eq!(pending.note.as_deref(), Some("Completion note"));
    h.task_action(task, "done").unwrap();
    let result: i64 = h
        .conn()
        .query_row(
            "SELECT result_msg_id FROM tasks WHERE id = ?1",
            [task],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(result, message);
}

#[test]
fn harness_version_mismatch_waits_even_when_user_marks_done() {
    use serde_json::json;
    let h = hub();
    let (code, _, master, _, worker) = setup_room(&h);
    let profile = harness_profile(
        json!([{"id": "work", "label": "Design", "instructions": "Do work",
        "gates": [{"id": "mock-check", "params": {"mode": "pass"}, "on_stuck": "allow_self_check"}]}]),
    );
    h.create_profile_tasks(&master, &profile).unwrap();
    h.conn()
        .execute("UPDATE plan_gate_versions SET version = 99", [])
        .unwrap();
    assert!(
        h.update_task(&worker, 1, "done", None, None)
            .unwrap()
            .contains("waiting on user")
    );
    h.task_action(1, "done").unwrap();
    let task = &h.room_tasks(&code).unwrap()[0].tasks[0];
    assert_eq!(task.state, "needs_user");
    assert!(
        task.note
            .as_deref()
            .unwrap()
            .contains("snapshotted version")
    );
    let (result, resolution): (String, String) = h
        .conn()
        .query_row(
            "SELECT result, resolution FROM task_gate_state WHERE task_id = 1",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(result, "wait");
    assert_eq!(resolution, "version_mismatch");
}

#[test]
fn harness_deadline_and_missing_peer_apply_and_record_fallback() {
    use serde_json::json;
    let h = hub();
    let (code, _, master, _, worker) = setup_room(&h);
    let profile = harness_profile(json!([
        {"id": "deadline", "label": "Design", "instructions": "Review", "gates": [
            {"id": "mock-check", "params": {"mode": "peer", "label": "Planning"}}
        ]},
        {"id": "missing-peer", "label": "Design", "instructions": "Check", "gates": [
            {"id": "mock-check", "params": {"mode": "peer", "label": "Design"}, "on_stuck": "allow_self_check"}
        ]}
    ]));
    h.create_profile_tasks(&master, &profile).unwrap();
    assert!(
        h.update_task(&worker, 1, "done", None, None)
            .unwrap()
            .contains("waiting on provider")
    );
    assert!(
        h.update_task(&worker, 2, "done", None, None)
            .unwrap()
            .contains("to done")
    );
    {
        let conn = h.conn();
        conn.execute(
            "UPDATE task_gate_state SET deadline = 0 WHERE task_id = 1",
            [],
        )
        .unwrap();
        let room = conn
            .query_row("SELECT id FROM rooms WHERE code = ?1", [&code], |row| {
                row.get(0)
            })
            .unwrap();
        dispatch::recheck_gates(&conn, room).unwrap();
        let resolutions: Vec<String> = conn
            .prepare("SELECT resolution FROM task_gate_state ORDER BY task_id")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        assert_eq!(resolutions, ["ask_user", "allow_self_check"]);
    }
    assert_eq!(h.room_tasks(&code).unwrap()[0].tasks[0].state, "needs_user");
    h.task_action(1, "done").unwrap();
    assert_eq!(h.room_tasks(&code).unwrap()[0].tasks[0].state, "done");
}

#[test]
fn harness_evaluates_every_gate_and_merges_by_priority() {
    use serde_json::json;
    for (first, second, expected) in [
        ("user", "reject", "blocked"),
        ("reject", "user", "blocked"),
        ("pass", "user", "needs_user"),
        ("user", "pass", "needs_user"),
    ] {
        let h = hub();
        let (code, _, master, _, worker) = setup_room(&h);
        let profile = harness_profile(
            json!([{"id": "work", "label": "Design", "instructions": "Do work", "gates": [
                {"id": "mock-check", "params": {"mode": first}},
                {"id": "mock-review", "params": {"mode": second}}
            ]}]),
        );
        h.create_profile_tasks(&master, &profile).unwrap();
        h.update_task(&worker, 1, "done", None, None).unwrap();
        assert_eq!(h.room_tasks(&code).unwrap()[0].tasks[0].state, expected);
        let conn = h.conn();
        let results: Vec<String> = conn
            .prepare("SELECT result FROM task_gate_state ORDER BY gate_id")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        let stored_result = |mode| if mode == "user" { "wait" } else { mode };
        assert_eq!(results, [stored_result(first), stored_result(second)]);
    }
}

#[test]
fn harness_preserves_user_decision_while_a_second_gate_waits_across_restart() {
    use serde_json::json;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("harness.db");
    let h = Hub::new(db::open(&path).unwrap());
    let (code, _, master, _, worker) = setup_room(&h);
    let profile = harness_profile(json!([
        {"id": "peer", "label": "Planning", "instructions": "Peer work"},
        {"id": "work", "label": "Design", "instructions": "Wait for two independent gates", "gates": [
            {"id": "mock-check", "params": {"mode": "user"}},
            {"id": "mock-review", "params": {"mode": "step", "step": "peer"}}
        ]}
    ]));
    h.create_profile_tasks(&master, &profile).unwrap();
    h.update_task(&worker, 2, "done", None, Some("work finished"))
        .unwrap();
    h.task_action(2, "done").unwrap();
    assert_eq!(h.room_tasks(&code).unwrap()[0].tasks[1].state, "needs_user");

    drop(h);
    let h = Hub::new(db::open(&path).unwrap());
    h.reset_interrupted_tasks().unwrap();
    assert_eq!(h.room_tasks(&code).unwrap()[0].tasks[1].state, "needs_user");
    h.update_task(&master, 1, "done", None, None).unwrap();
    let plans = h.room_tasks(&code).unwrap();
    assert_eq!(plans[0].tasks[1].state, "done");
    assert_eq!(plans[0].tasks[1].note.as_deref(), Some("work finished"));
}

fn software_task(level: &str) -> crate::harness::profiles::software::SoftwareTask {
    serde_json::from_value(serde_json::json!({
        "label": "Design", "title": "Change the layout", "level": level,
        "done_when": ["Layout fits mobile"]
    }))
    .unwrap()
}

fn verified_software_task(h: &Hub, worker: &str, task: i64) -> String {
    let evidence: Vec<crate::harness::profiles::software::verification::Evidence> =
        serde_json::from_value(serde_json::json!([
            {"criterion": 1, "detail": "Checked the 390px artboard"}
        ]))
        .unwrap();
    h.update_task_with_evidence(worker, task, "done", None, None, &evidence)
        .unwrap()
}

#[test]
fn software_deep_task_requires_a_different_provider_and_stops_after_two_reviews() {
    let h = hub();
    let (code, _, master, _, worker) = setup_room(&h);
    h.create_software_tasks(&master, &[software_task("deep")])
        .unwrap();
    let task = h.room_tasks(&code).unwrap()[0].tasks[0].id;
    assert!(verified_software_task(&h, &worker, task).contains("waiting on provider"));
    assert!(h.review_task(&worker, task, 1, &[]).is_err());
    assert!(h.review_task(&master, task, 2, &[]).is_err());
    h.review_task(&master, task, 1, &["Mobile landscape is missing".into()])
        .unwrap();
    assert_eq!(h.room_tasks(&code).unwrap()[0].tasks[0].state, "queued");
    assert!(h.update_task(&worker, task, "done", None, None).is_err());

    assert!(verified_software_task(&h, &worker, task).contains("waiting on provider"));
    assert!(h.review_task(&master, task, 1, &[]).is_err());
    h.review_task(&master, task, 2, &["Landscape clips the footer".into()])
        .unwrap();
    let plans = h.room_tasks(&code).unwrap();
    assert_eq!(plans[0].tasks[0].state, "needs_user");
    assert!(
        plans[0].tasks[0]
            .note
            .as_deref()
            .unwrap()
            .contains("Landscape clips the footer")
    );
    assert!(h.review_task(&master, task, 3, &[]).is_err());
    assert!(h.messages(&code, 0).unwrap().iter().any(|message| {
        message.body.contains("User decision required")
            && message.body.contains("Landscape clips the footer")
    }));
    let decision = || -> Option<String> {
        h.conn()
            .query_row(
                "SELECT decision FROM software_task_checks WHERE task_id = ?1",
                [task],
                |row| row.get(0),
            )
            .unwrap()
    };
    assert_eq!(decision(), None);

    h.task_action(task, "done").unwrap();
    let plans = h.room_tasks(&code).unwrap();
    assert_eq!(plans[0].tasks[0].state, "done");
    assert_eq!(decision().as_deref(), Some("user_override"));
    assert!(h.messages(&code, 0).unwrap().iter().any(|message| {
        message
            .body
            .contains("User marked the task done. Verification was skipped.")
    }));
    assert!(
        plans[0].tasks[0]
            .note
            .as_deref()
            .unwrap()
            .contains("Verification was skipped")
    );
}

#[test]
fn software_deep_task_completes_with_an_independent_approval_or_a_visible_self_check() {
    for independent in [true, false] {
        let h = hub();
        let (code, master_id, master, worker_id, worker) = setup_room(&h);
        if !independent {
            h.conn().execute(
                "UPDATE members SET app = (SELECT app FROM members WHERE id = ?2) WHERE id = ?1",
                params![master_id, worker_id],
            ).unwrap();
        }
        h.create_software_tasks(&master, &[software_task("deep")])
            .unwrap();
        let task = h.room_tasks(&code).unwrap()[0].tasks[0].id;
        verified_software_task(&h, &worker, task);
        let plan_completed = || {
            h.messages(&code, 0).unwrap().iter().any(|message| {
                message.body.starts_with("Plan #") && message.body.contains(" complete:")
            })
        };
        if independent {
            assert_eq!(
                h.room_tasks(&code).unwrap()[0].tasks[0].state,
                "waiting_provider"
            );
            assert!(!plan_completed());
            h.review_task(&master, task, 1, &[]).unwrap();
        }
        let plans = h.room_tasks(&code).unwrap();
        assert_eq!(plans[0].tasks[0].state, "done");
        assert!(plan_completed());
        let self_check = plans[0].tasks[0]
            .note
            .as_deref()
            .is_some_and(|note| note.contains("no independent reviewer"));
        assert_eq!(self_check, !independent);
        let decision: Option<String> = h
            .conn()
            .query_row(
                "SELECT decision FROM software_task_checks WHERE task_id = ?1",
                [task],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(decision.as_deref(), (!independent).then_some("self_check"));
        assert_eq!(
            h.messages(&code, 0)
                .unwrap()
                .iter()
                .any(|message| { message.body.contains("no independent reviewer") }),
            !independent
        );
    }
}

#[test]
fn software_task_reminds_once_when_turn_replies_lack_evidence() {
    let h = hub();
    let (code, _, master, worker, _) = setup_room(&h);
    h.create_software_tasks(&master, &[software_task("standard")])
        .unwrap();
    h.dispatch_for_test(&code);
    let task = h.room_tasks(&code).unwrap()[0].tasks[0].id;
    for expected in ["queued", "blocked"] {
        let turn = h.turn_start(worker).unwrap();
        h.begin_task_turn(worker, &turn).unwrap();
        h.settle_task_turn(
            worker,
            Instant::now(),
            false,
            &turn,
            Some(("Work complete", None)),
            None,
        )
        .unwrap();
        assert_eq!(task_status(&h, task), expected);
    }
    let reminders = h
        .messages(&code, 0)
        .unwrap()
        .into_iter()
        .filter(|msg| msg.body.contains("Send evidence for every criterion"))
        .count();
    assert_eq!(reminders, 1);
}

#[test]
fn a_master_cannot_block_another_members_task() {
    let h = hub();
    let (_code, _, key, _, _) = setup_room_with_worker(&h, "codex");
    h.create_tasks(&key, &[spec(None, "Design", "Draw", None)])
        .unwrap();
    let task: i64 = h
        .conn()
        .query_row("SELECT id FROM tasks", [], |row| row.get(0))
        .unwrap();
    let before = task_status(&h, task);
    let error = h
        .update_task(&key, task, "blocked", None, Some("Missing input"))
        .unwrap_err();
    assert_eq!(error.to_string(), "Only the assignee can set this status");
    assert_eq!(task_status(&h, task), before);
}

#[tokio::test]
async fn an_expired_permission_request_posts_an_event_and_blocks_its_task() {
    let h = std::sync::Arc::new(hub());
    let (room, master, worker, key) = assigned_worker(&h, "Code");
    let turn = h.turn_start(worker).unwrap();
    h.begin_task_turn(worker, &turn).unwrap();
    h.read(&key).unwrap();
    let ask = |command: &str| {
        let denial = crate::permissions::Denial {
            tool_name: "Bash".into(),
            input: serde_json::json!({"command": command}),
        };
        h.add_permission_requests(worker, &[denial]).unwrap()[0]
    };
    let (old, recent) = (ask("cargo test"), ask("cargo doc"));
    h.settle_task_turn(
        worker,
        Instant::now(),
        false,
        &turn,
        Some(("waiting", None)),
        None,
    )
    .unwrap();
    h.active_turns.lock().unwrap().clear();
    assert_eq!(task_status(&h, 1), "running");
    let age = |id: i64| {
        h.conn()
            .execute(
                "UPDATE permission_requests SET created_at = created_at - ?1 WHERE id = ?2",
                [REQUEST_TTL_SECS + 60, id],
            )
            .unwrap();
    };
    let expired = |id: i64| {
        let text = format!("Permission request #{id} for `");
        let messages = h.messages(&room, 0).unwrap();
        messages
            .iter()
            .filter(|m| m.body.starts_with(&text))
            .count()
    };
    let ct = tokio_util::sync::CancellationToken::new();
    let sweep = async |id: i64| {
        age(id);
        let looped = tokio::spawn(gate_timeouts::gate_timeout_loop(
            h.clone(),
            ct.child_token(),
        ));
        for _ in 0..200 {
            if expired(id) > 0 {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        looped.abort();
        assert_eq!(expired(id), 1);
    };
    sweep(old).await;
    assert_eq!(
        task_status(&h, 1),
        "running",
        "the other request can still be answered"
    );
    sweep(recent).await;
    assert_eq!(task_status(&h, 1), "blocked");
    let (note, plan_report): (String, i64) = h
        .conn()
        .query_row(
            "SELECT (SELECT note FROM tasks WHERE id = 1),
                    (SELECT count(*) FROM inbox i JOIN messages m ON m.id = i.message_id
                     WHERE i.member_id = ?1 AND m.body LIKE 'Plan #% blocked:%')",
            [master],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert!(note.contains("cargo doc"), "{note}");
    assert_eq!(plan_report, 1, "the Master hears about the blocked plan");
}

/// End the member's turn on its open task with a provider error or a reply.
fn end_turn(h: &Hub, member: i64, key: &str, reply: Option<&str>, error: Option<&str>) {
    let turn = h.turn_start(member).unwrap();
    h.begin_task_turn(member, &turn).unwrap();
    h.read(key).unwrap();
    let reply = reply.map(|text| (text, None));
    h.settle_task_turn(member, Instant::now(), false, &turn, reply, error)
        .unwrap();
}

fn pending_wakes(h: &Hub, member: i64) -> i64 {
    h.conn()
        .query_row(
            "SELECT count(*) FROM inbox WHERE member_id = ?1 AND wake = 1 AND delivered_at IS NULL",
            [member],
            |r| r.get(0),
        )
        .unwrap()
}

fn count_messages(h: &Hub, room: &str, part: &str) -> usize {
    let messages = h.messages(room, 0).unwrap();
    messages.iter().filter(|m| m.body.contains(part)).count()
}

#[test]
fn a_turn_that_fails_after_hub_read_is_retried_then_reported() {
    let h = hub();
    let (room, master, worker, key) = assigned_worker(&h, "Code");
    let master_key = h.agent_job(master).unwrap().unwrap().key;
    h.read(&master_key).unwrap();
    for attempt in 1..=3 {
        assert_eq!(pending_wakes(&h, worker), 1, "attempt {attempt}");
        assert_eq!(h.turn_start(worker).unwrap().exec_task_id, Some(1));
        assert_eq!(pending_wakes(&h, master), 0, "attempt {attempt}");
        end_turn(&h, worker, &key, None, Some("connection lost"));
        assert_eq!(task_status(&h, 1), "failed");
    }
    assert_eq!(pending_wakes(&h, worker), 0, "no fourth automatic attempt");
    assert_eq!(
        count_messages(&h, &room, "stopped after 3 failed attempts"),
        1
    );
    assert_eq!(count_messages(&h, &room, "Plan #1 blocked:"), 1);
    assert_eq!(pending_wakes(&h, master), 1, "the Master hears about it");

    h.task_action(1, "retry").unwrap();
    assert!(h.wake_now.lock().unwrap().contains(&worker));
    end_turn(&h, worker, &key, None, Some("connection lost"));
    assert_eq!(pending_wakes(&h, worker), 1, "Retry starts a new count");
    end_turn(&h, worker, &key, Some("All good"), None);
    assert_eq!(task_status(&h, 1), "done");
    assert_eq!(count_messages(&h, &room, "Plan #1 complete:"), 1);
}

#[test]
fn resume_restarts_a_task_that_used_up_its_attempts() {
    let h = hub();
    let (_, _, worker, key) = assigned_worker(&h, "Code");
    for _ in 0..3 {
        end_turn(&h, worker, &key, None, Some("connection lost"));
    }
    h.resume_agent(worker).unwrap();
    assert_eq!(h.turn_start(worker).unwrap().exec_task_id, Some(1));
    end_turn(&h, worker, &key, None, Some("connection lost"));
    assert_eq!(pending_wakes(&h, worker), 1, "Resume starts a new count");
}

#[test]
fn a_permission_decision_restarts_a_task_that_used_up_its_attempts() {
    let h = hub();
    let (_, _, worker, key) = assigned_worker(&h, "Code");
    let turn = h.turn_start(worker).unwrap();
    h.begin_task_turn(worker, &turn).unwrap();
    let denial = serde_json::from_value(
        serde_json::json!({"tool_name": "Bash", "tool_input": {"command": "ls -la"}}),
    )
    .unwrap();
    let request = h.add_permission_requests(worker, &[denial]).unwrap()[0];
    for _ in 0..3 {
        end_turn(&h, worker, &key, None, Some("connection lost"));
    }
    h.decide_permission(request, "once", None, None).unwrap();
    assert_eq!(h.turn_start(worker).unwrap().exec_task_id, Some(1));
    end_turn(&h, worker, &key, None, Some("connection lost"));
    assert_eq!(
        pending_wakes(&h, worker),
        1,
        "a decision starts a new count"
    );
}

#[test]
fn a_hub_restart_keeps_tasks_that_wait_for_an_answer() {
    for target in ["user", "provider"] {
        let h = hub();
        let (_, _, worker, key) = assigned_worker(&h, "Code");
        let turn = h.turn_start(worker).unwrap();
        h.begin_task_turn(worker, &turn).unwrap();
        h.read(&key).unwrap();
        h.update_task(&key, 1, "waiting", Some(target), Some("which color?"))
            .unwrap();
        h.reset_interrupted_tasks().unwrap();
        let waiting_on: Option<String> = h
            .conn()
            .query_row("SELECT waiting_on FROM tasks WHERE id = 1", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(task_status(&h, 1), "running", "{target}");
        assert_eq!(waiting_on.as_deref(), Some(target));
        assert_eq!(pending_wakes(&h, worker), 0, "{target}");
    }
}

#[test]
fn the_master_hears_again_when_a_blocked_plan_moves_on() {
    let h = hub();
    let (room, _, _, key) = assigned_worker(&h, "Code");
    let block = || {
        h.update_task(&key, 1, "blocked", None, Some("needs a key"))
            .unwrap()
    };
    block();
    assert_eq!(count_messages(&h, &room, "Plan #1 blocked:"), 1);
    h.task_action(1, "retry").unwrap();
    block();
    assert_eq!(count_messages(&h, &room, "Plan #1 blocked:"), 2);
    h.task_action(1, "done").unwrap();
    assert_eq!(count_messages(&h, &room, "Plan #1 complete:"), 1);
}

#[test]
fn the_master_hears_about_each_task_that_stops_in_a_reported_plan() {
    let h = hub();
    let (room, _, key, worker, wk) = setup_room_with_worker(&h, "codex");
    h.create_tasks(
        &key,
        &[
            spec(None, "Design", "First", None),
            spec(None, "Design", "Second", None),
        ],
    )
    .unwrap();
    h.dispatch_for_test(&room);
    let reports = || count_messages(&h, &room, "Plan #1 blocked:");

    h.update_task(&wk, 1, "blocked", None, Some("needs a key"))
        .unwrap();
    assert_eq!(reports(), 1);
    // An automatic retry of another task is not news.
    end_turn(&h, worker, &wk, None, Some("connection lost"));
    assert_eq!(task_status(&h, 2), "failed");
    end_turn(&h, worker, &wk, None, Some("connection lost"));
    assert_eq!(reports(), 1);
    end_turn(&h, worker, &wk, None, Some("connection lost"));
    assert_eq!(reports(), 2, "the third failure stops task 2");
    h.task_action(2, "retry").unwrap();
    h.update_task(&wk, 2, "blocked", None, Some("needs a login"))
        .unwrap();
    assert_eq!(reports(), 3);
}

/// Two tasks by the worker: the first is blocked and the second used up its attempts.
fn two_stopped_tasks() -> (Hub, String, i64, String) {
    let h = hub();
    let (room, _, key, worker, wk) = setup_room_with_worker(&h, "codex");
    h.create_tasks(
        &key,
        &[
            spec(None, "Design", "First", None),
            spec(None, "Design", "Second", None),
        ],
    )
    .unwrap();
    h.dispatch_for_test(&room);
    h.update_task(&wk, 1, "blocked", None, Some("needs a key"))
        .unwrap();
    for _ in 0..3 {
        end_turn(&h, worker, &wk, None, Some("connection lost"));
    }
    assert_eq!(count_messages(&h, &room, "Plan #1 blocked:"), 2);
    (h, room, worker, wk)
}

#[test]
fn restarting_one_stopped_task_does_not_repeat_the_report() {
    for action in ["retry", "resume"] {
        let (h, room, worker, wk) = two_stopped_tasks();
        let reports = || count_messages(&h, &room, "Plan #1 blocked:");

        if action == "retry" {
            h.task_action(2, "retry").unwrap();
        } else {
            h.resume_agent(worker).unwrap();
        }
        assert_eq!(
            h.turn_start(worker).unwrap().exec_task_id,
            Some(2),
            "{action}"
        );
        end_turn(&h, worker, &wk, None, Some("connection lost"));
        assert_eq!(reports(), 2, "{action}: task 1 is still blocked");
        assert_eq!(task_status(&h, 2), "failed", "{action}");

        end_turn(&h, worker, &wk, None, Some("connection lost"));
        end_turn(&h, worker, &wk, None, Some("connection lost"));
        assert_eq!(reports(), 3, "{action}: task 2 stopped again");
    }
}

#[test]
fn the_plan_outcome_is_reported_after_the_last_stopped_task_moves_on() {
    let (h, room, worker, wk) = two_stopped_tasks();
    let blocked = || count_messages(&h, &room, "Plan #1 blocked:");
    let complete = || count_messages(&h, &room, "Plan #1 complete:");

    h.task_action(2, "retry").unwrap();
    end_turn(&h, worker, &wk, Some("All good"), None);
    assert_eq!(task_status(&h, 2), "done");
    assert_eq!(blocked(), 2, "task 1 is still blocked");
    assert_eq!(complete(), 0);

    h.task_action(1, "retry").unwrap();
    end_turn(&h, worker, &wk, Some("All good"), None);
    assert_eq!(task_status(&h, 1), "done");
    assert_eq!(complete(), 1);
    assert_eq!(blocked(), 2);
}

/// A deep task by Codex (the worker) in review, with Claude (the Master) as the only reviewer.
/// With `third`, Antigravity can review as well.
struct ReviewRoom {
    h: Hub,
    room: String,
    author_key: String,
    reviewer: i64,
    reviewer_key: String,
    third: Option<i64>,
}

fn review_room(third: bool, reviewer_quota: bool) -> ReviewRoom {
    let h = hub();
    let (room, reviewer, reviewer_key, author, author_key) = setup_room_with_worker(&h, "codex");
    h.update_member_labels(author, &[label_id(&h, "Design")], None, None)
        .unwrap();
    let third = third.then(|| {
        h.launch_test_agent(&room, crate::agents::Provider::Antigravity, &["Planning"])
            .unwrap()
    });
    let mut task = serde_json::json!({
        "label": "Design", "title": "Change the layout", "level": "deep", "provider": "codex",
        "done_when": ["Layout fits mobile"]
    });
    task["brief"] = "Do it".into();
    h.create_software_tasks(&reviewer_key, &[serde_json::from_value(task).unwrap()])
        .unwrap();
    h.dispatch_for_test(&room);
    h.read(&reviewer_key).unwrap();
    if reviewer_quota {
        h.conn()
            .execute(
                "UPDATE members SET quota_until = unixepoch() + 3600 WHERE id = ?1",
                [reviewer],
            )
            .unwrap();
    }
    verified_software_task(&h, &author_key, 1);
    ReviewRoom {
        h,
        room,
        author_key,
        reviewer,
        reviewer_key,
        third,
    }
}

impl ReviewRoom {
    fn view(&self) -> serde_json::Value {
        serde_json::to_value(&self.h.room_tasks(&self.room).unwrap()[0].tasks[0]).unwrap()
    }

    fn assigned(&self) -> Option<i64> {
        self.h
            .conn()
            .query_row(
                "SELECT reviewer_id FROM software_reviews ORDER BY round DESC LIMIT 1",
                [],
                |r| r.get(0),
            )
            .optional()
            .unwrap()
    }

    fn end_reviewer_turn(&self, error: Option<&str>) {
        end_turn(
            &self.h,
            self.reviewer,
            &self.reviewer_key,
            error.is_none().then_some("Looks fine"),
            error,
        );
    }
}

#[test]
fn a_reviewer_out_of_quota_is_skipped_or_the_user_is_told() {
    let r = review_room(true, true);
    assert_eq!(r.assigned(), r.third);
    assert_eq!(r.view()["state"], "waiting_provider");

    let r = review_room(false, true);
    assert_eq!(r.assigned(), None);
    let view = r.view();
    assert_eq!(view["state"], "needs_user", "never a silent self-check");
    assert!(
        view["note"]
            .as_str()
            .unwrap()
            .contains("No independent reviewer is available"),
        "{view}"
    );
    r.h.conn()
        .execute("UPDATE members SET quota_until = NULL", [])
        .unwrap();
    r.h.dispatch_for_test(&r.room);
    assert_eq!(r.assigned(), Some(r.reviewer));
    assert_eq!(r.view()["state"], "waiting_provider");
}

#[test]
fn a_reviewer_that_never_submits_is_reminded_once_then_replaced() {
    for third in [true, false] {
        let r = review_room(third, false);
        assert_eq!(r.assigned(), Some(r.reviewer));
        r.end_reviewer_turn(None);
        assert_eq!(pending_wakes(&r.h, r.reviewer), 1, "one reminder");
        assert_eq!(r.assigned(), Some(r.reviewer));
        r.end_reviewer_turn(Some("connection lost"));
        assert_eq!(pending_wakes(&r.h, r.reviewer), 0, "no second reminder");
        if third {
            assert_eq!(r.assigned(), r.third);
            assert_eq!(pending_wakes(&r.h, r.third.unwrap()), 1);
            assert_eq!(r.view()["state"], "waiting_provider");
            assert!(r.h.review_task(&r.reviewer_key, 1, 1, &[]).is_err());
            continue;
        }
        let view = r.view();
        assert_eq!(view["state"], "needs_user");
        assert_eq!(view["can_request_review"], true);
        r.h.task_action(1, "review").unwrap();
        assert_eq!(r.view()["state"], "waiting_provider");
        assert_eq!(pending_wakes(&r.h, r.reviewer), 1, "asked again");
        r.h.review_task(&r.reviewer_key, 1, 1, &[]).unwrap();
        assert_eq!(task_status(&r.h, 1), "done");
    }
}

#[test]
fn a_reviewer_waiting_for_a_permission_decision_keeps_its_review() {
    let r = review_room(true, false);
    // Only rooms without a stored mode let an agent end its turn to wait for a decision.
    r.h.conn()
        .execute("UPDATE rooms SET permission_mode = NULL", [])
        .unwrap();
    r.h.request_permission(&r.reviewer_key, "Bash", "gh pr view 1", None)
        .unwrap();
    for _ in 0..2 {
        r.end_reviewer_turn(None);
        assert_eq!(pending_wakes(&r.h, r.reviewer), 0, "no reminder");
        assert_eq!(r.assigned(), Some(r.reviewer));
    }
    let request = r.h.permission_requests(&r.room).unwrap()[0].id;
    r.h.decide_permission(request, "once", None, None).unwrap();
    assert_eq!(pending_wakes(&r.h, r.reviewer), 1, "the decision wakes it");
    r.end_reviewer_turn(None);
    assert_eq!(pending_wakes(&r.h, r.reviewer), 1, "now it is reminded");
    r.end_reviewer_turn(None);
    assert_eq!(r.assigned(), r.third);
}

#[test]
fn a_review_that_arrives_after_the_deadline_still_counts() {
    for findings in [vec![], vec!["Footer is clipped".to_string()]] {
        let r = review_room(false, false);
        r.h.conn()
            .execute("UPDATE task_gate_state SET deadline = 1", [])
            .unwrap();
        gate_timeouts::check_waiting_rooms(&r.h).unwrap();
        assert_eq!(r.view()["state"], "needs_user");
        r.h.review_task(&r.reviewer_key, 1, 1, &findings).unwrap();
        let expected = if findings.is_empty() {
            "done"
        } else {
            "queued"
        };
        assert_eq!(task_status(&r.h, 1), expected);
    }
}

#[test]
fn the_user_can_allow_one_more_review_round() {
    let r = review_room(false, false);
    let find = |round: i64| {
        let findings = [format!("Problem {round}")];
        r.h.review_task(&r.reviewer_key, 1, round, &findings)
            .unwrap();
    };
    assert_eq!(r.view()["can_request_review"], false);
    assert!(r.h.task_action(1, "review").is_err());
    find(1);
    verified_software_task(&r.h, &r.author_key, 1);
    find(2);
    for round in [3, 4] {
        assert_eq!(r.view()["state"], "needs_user");
        assert_eq!(r.view()["can_request_review"], true);
        r.h.task_action(1, "review").unwrap();
        assert_eq!(task_status(&r.h, 1), "queued");
        assert_eq!(
            count_messages(&r.h, &r.room, "User allowed another review round"),
            round - 2
        );
        verified_software_task(&r.h, &r.author_key, 1);
        assert_eq!(r.view()["state"], "waiting_provider");
        if round == 3 {
            find(3);
        }
    }
    r.h.review_task(&r.reviewer_key, 1, 4, &[]).unwrap();
    assert_eq!(task_status(&r.h, 1), "done");
}

#[test]
fn a_retried_task_waits_while_its_assignee_has_another_open_task() {
    let h = hub();
    let (room, _, master, worker, worker_key) = setup_room_with_worker(&h, "codex");
    let mut specs = [
        spec(None, "Design", "First", None),
        spec(None, "Design", "Second", None),
    ];
    for task in &mut specs {
        task.provider = Some("codex".into());
    }
    h.create_tasks(&master, &specs).unwrap();
    h.dispatch_for_test(&room);
    h.update_task(&worker_key, 1, "blocked", None, Some("missing token"))
        .unwrap();
    assert_eq!(task_status(&h, 2), "queued");

    h.task_action(1, "retry").unwrap();
    assert_eq!(task_status(&h, 1), "todo");
    assert_eq!(task_status(&h, 2), "queued");

    end_turn(
        &h,
        worker,
        &worker_key,
        Some("DONE. Second is finished."),
        None,
    );
    assert_eq!(task_status(&h, 2), "done");
    assert_eq!(task_status(&h, 1), "queued");
    assert_eq!(pending_wakes(&h, worker), 1);
}

#[test]
fn a_stopped_task_does_not_hold_back_a_retried_task() {
    for retry_before_it_stops in [false, true] {
        let h = hub();
        let (room, _, master, worker, worker_key) = setup_room_with_worker(&h, "codex");
        let mut specs = [
            spec(None, "Design", "First", None),
            spec(None, "Design", "Second", None),
        ];
        for task in &mut specs {
            task.provider = Some("codex".into());
        }
        h.create_tasks(&master, &specs).unwrap();
        h.dispatch_for_test(&room);
        h.update_task(&worker_key, 1, "blocked", None, Some("missing token"))
            .unwrap();
        if retry_before_it_stops {
            h.task_action(1, "retry").unwrap();
            assert_eq!(task_status(&h, 1), "todo");
        }
        for _ in 0..3 {
            end_turn(&h, worker, &worker_key, None, Some("connection lost"));
        }
        if !retry_before_it_stops {
            h.task_action(1, "retry").unwrap();
        }

        assert_eq!(task_status(&h, 1), "queued", "{retry_before_it_stops}");
        assert_eq!(task_status(&h, 2), "blocked", "{retry_before_it_stops}");
        assert_eq!(h.turn_start(worker).unwrap().exec_task_id, Some(1));
        assert_eq!(count_messages(&h, &room, "Task #2 is set aside"), 1);
    }
}

#[test]
fn the_reply_leaves_every_task_that_was_updated_in_the_turn() {
    let h = hub();
    let (room, master_id, master, _, _) = setup_room_with_worker(&h, "codex");
    let specs = [
        spec(None, "Planning", "Design the screen", None),
        spec(None, "Design", "Obsolete", None),
    ];
    h.create_tasks(&master, &specs).unwrap();
    h.dispatch_for_test(&room);
    let turn = h.turn_start(master_id).unwrap();
    h.begin_task_turn(master_id, &turn).unwrap();
    h.read(&master).unwrap();
    h.update_task(&master, 1, "waiting", Some("user"), Some("Which option?"))
        .unwrap();
    h.update_task(&master, 2, "cancelled", None, None).unwrap();

    h.settle_task_turn(
        master_id,
        Instant::now(),
        false,
        &turn,
        Some(("Choose option A or B.", None)),
        None,
    )
    .unwrap();

    assert_eq!(task_status(&h, 1), "running");
    assert_eq!(h.room_tasks(&room).unwrap()[0].tasks[0].state, "needs_user");
}

#[test]
fn a_reviewer_added_while_the_review_waits_on_the_user_is_assigned() {
    let r = review_room(false, false);
    r.end_reviewer_turn(None);
    r.end_reviewer_turn(None);
    assert_eq!(r.view()["state"], "needs_user");

    let added =
        r.h.launch_test_agent(
            &r.room,
            crate::agents::Provider::Antigravity,
            &["Design review"],
        )
        .unwrap();
    gate_timeouts::check_waiting_rooms(&r.h).unwrap();

    assert_eq!(r.view()["state"], "waiting_provider");
    assert_eq!(r.assigned(), Some(added));
    assert_eq!(pending_wakes(&r.h, added), 1);
}

#[test]
fn a_chat_turn_that_leaves_the_task_open_is_asked_for_the_outcome_once() {
    for (reply, expected) in [
        ("DONE. Built and tested.", "done"),
        ("Still looking at it.", "needs_user"),
    ] {
        let h = hub();
        let (room, _, worker, key) = assigned_worker(&h, "Code");
        h.post_user(&room, "@Codex how is it going?").unwrap();
        end_turn(&h, worker, &key, Some("DONE. Almost there."), None);
        assert_eq!(task_status(&h, 1), "running");
        assert_eq!(count_messages(&h, &room, "Report task #1"), 1);
        assert_eq!(pending_wakes(&h, worker), 1);

        end_turn(&h, worker, &key, Some(reply), None);
        assert_eq!(h.room_tasks(&room).unwrap()[0].tasks[0].state, expected);
        assert_eq!(count_messages(&h, &room, "Report task #1"), 1, "{reply}");
        assert_eq!(pending_wakes(&h, worker), 0, "{reply}");
    }
}

#[test]
fn a_question_that_the_asked_agent_cannot_answer_goes_to_the_user() {
    for case in ["failed", "removed", "answered"] {
        let h = hub();
        let (room, _, worker, key) = assigned_worker(&h, "Code");
        let asked = h
            .launch_test_agent(&room, crate::agents::Provider::Antigravity, &["Design"])
            .unwrap();
        let asked_key = member_key(&h, asked);
        let turn = h.turn_start(worker).unwrap();
        h.begin_task_turn(worker, &turn).unwrap();
        h.read(&key).unwrap();
        h.post_agent(&key, "ASK @Antigravity which colour?", None)
            .unwrap();
        let reply = Some(("ASK @Antigravity which colour?", None));
        h.settle_task_turn(worker, Instant::now(), false, &turn, reply, None)
            .unwrap();
        assert_eq!(
            h.room_tasks(&room).unwrap()[0].tasks[0].state,
            "waiting_provider"
        );

        match case {
            "failed" => end_turn(&h, asked, &asked_key, None, Some("stream disconnected")),
            "removed" => h.remove_member(asked).unwrap(),
            _ => {
                let turn = h.turn_start(asked).unwrap();
                h.begin_task_turn(asked, &turn).unwrap();
                h.read(&asked_key).unwrap();
                h.post_agent(&asked_key, "@Codex blue", None).unwrap();
                h.settle_task_turn(
                    asked,
                    Instant::now(),
                    false,
                    &turn,
                    Some(("Sent.", None)),
                    None,
                )
                .unwrap();
            }
        }

        let expected = if case == "answered" {
            "waiting_provider"
        } else {
            "needs_user"
        };
        assert_eq!(
            h.room_tasks(&room).unwrap()[0].tasks[0].state,
            expected,
            "{case}"
        );
    }
}

#[test]
fn an_answer_without_a_mention_also_wakes_the_only_assignee_that_waits_for_the_user() {
    let h = hub();
    let (room, master, worker, key) = assigned_worker(&h, "Code");
    let master_key = member_key(&h, master);
    let ask_the_user = |member: i64, key: &str, task: i64| {
        let turn = h.turn_start(member).unwrap();
        h.begin_task_turn(member, &turn).unwrap();
        h.read(key).unwrap();
        h.update_task(key, task, "waiting", Some("user"), Some("Which one?"))
            .unwrap();
        h.settle_task_turn(
            member,
            Instant::now(),
            false,
            &turn,
            Some(("ASK", None)),
            None,
        )
        .unwrap();
    };
    ask_the_user(worker, &key, 1);
    h.read(&master_key).unwrap();

    h.post_user(&room, "A").unwrap();
    assert_eq!(pending_wakes(&h, worker), 1);
    assert_eq!(pending_wakes(&h, master), 1);
    assert_eq!(h.turn_start(worker).unwrap().exec_task_id, Some(1));
    h.read(&key).unwrap();

    h.create_tasks(&master_key, &[spec(None, "Planning", "Plan", None)])
        .unwrap();
    h.dispatch_for_test(&room);
    ask_the_user(master, &master_key, 2);
    h.post_user(&room, "B").unwrap();
    assert_eq!(pending_wakes(&h, worker), 0, "two tasks wait");
}

/// Start the worker's turn on task 1 and leave the task waiting for `waiting_on`.
fn wait_in_turn(h: &Hub, worker: i64, key: &str, waiting_on: &str) {
    let turn = h.turn_start(worker).unwrap();
    h.begin_task_turn(worker, &turn).unwrap();
    h.read(key).unwrap();
    h.update_task(key, 1, "waiting", Some(waiting_on), Some("Which colour?"))
        .unwrap();
    h.settle_task_turn(
        worker,
        Instant::now(),
        false,
        &turn,
        Some(("ASK", None)),
        None,
    )
    .unwrap();
}

#[test]
fn removal_moves_a_task_and_names_who_ran_it() {
    for ran in [false, true] {
        let h = hub();
        let (room, master, worker, key) = assigned_worker(&h, "Code");
        if ran {
            let turn = h.turn_start(worker).unwrap();
            h.begin_task_turn(worker, &turn).unwrap();
            h.read(&key).unwrap();
        }

        h.remove_member(worker).unwrap();

        assert_eq!(task_members(&h), vec![master]);
        assert_eq!(task_status(&h, 1), "queued");
        assert_eq!(h.turn_start(master).unwrap().exec_task_id, Some(1));
        assert_eq!(count_messages(&h, &room, "Task #1 moved from @Codex"), 1);
        assert_eq!(
            count_messages(&h, &room, "Continue the unfinished work from @Codex"),
            usize::from(ran),
            "ran: {ran}"
        );
    }
}

#[test]
fn removal_keeps_a_wait_until_the_user_answers() {
    let h = hub();
    let (room, master, worker, key) = assigned_worker(&h, "Code");
    let master_key = member_key(&h, master);
    wait_in_turn(&h, worker, &key, "user");
    h.read(&master_key).unwrap();

    h.remove_member(worker).unwrap();

    assert_eq!(task_members(&h), vec![master]);
    assert_eq!(h.room_tasks(&room).unwrap()[0].tasks[0].state, "needs_user");
    assert_eq!(pending_wakes(&h, master), 0, "the answer is still missing");
    h.post_user(&room, "Blue").unwrap();
    assert_eq!(h.turn_start(master).unwrap().exec_task_id, Some(1));
}

#[test]
fn removal_requeues_a_wait_when_nobody_is_free() {
    let h = hub();
    let (room, master, worker, key) = assigned_worker(&h, "Code");
    let master_key = member_key(&h, master);
    h.create_tasks(&master_key, &[spec(None, "Planning", "Own work", None)])
        .unwrap();
    h.dispatch_for_test(&room);
    wait_in_turn(&h, worker, &key, "user");

    h.remove_member(worker).unwrap();

    assert_eq!(task_members(&h), vec![master, master]);
    assert_eq!(task_status(&h, 1), "todo");
    end_turn(&h, master, &master_key, Some("DONE"), None);
    assert_eq!(task_status(&h, 1), "queued");
    assert_eq!(
        count_messages(&h, &room, "Last note on the task: Which colour?"),
        1
    );
}

#[test]
fn a_late_answer_reaches_the_new_assignee() {
    let h = hub();
    let (room, master, worker, key) = assigned_worker(&h, "Code");
    let asked = h
        .launch_test_agent(&room, crate::agents::Provider::Antigravity, &["Design"])
        .unwrap();
    let asked_key = member_key(&h, asked);
    let turn = h.turn_start(worker).unwrap();
    h.begin_task_turn(worker, &turn).unwrap();
    h.read(&key).unwrap();
    h.post_agent(&key, "ASK @Antigravity which colour?", None)
        .unwrap();
    let reply = Some(("ASK @Antigravity which colour?", None));
    h.settle_task_turn(worker, Instant::now(), false, &turn, reply, None)
        .unwrap();

    h.remove_member(worker).unwrap();
    assert_eq!(task_members(&h), vec![master]);
    assert_eq!(
        h.room_tasks(&room).unwrap()[0].tasks[0].state,
        "waiting_provider"
    );

    let turn = h.turn_start(asked).unwrap();
    h.begin_task_turn(asked, &turn).unwrap();
    h.read(&asked_key).unwrap();
    assert_eq!(turn.ask_asker_member_id, Some(master));
}

#[test]
fn removal_keeps_a_stopped_task_stopped_until_retry() {
    let h = hub();
    let (room, master, worker, key) = assigned_worker(&h, "Code");
    for _ in 0..3 {
        end_turn(&h, worker, &key, None, Some("connection lost"));
    }

    h.remove_member(worker).unwrap();

    assert_eq!(task_members(&h), vec![master]);
    assert_eq!(task_status(&h, 1), "blocked");
    h.task_action(1, "retry").unwrap();
    assert_eq!(task_status(&h, 1), "queued");
    assert_eq!(
        count_messages(&h, &room, "Continue the unfinished work from @Codex"),
        1
    );
}

#[test]
fn removal_asks_the_new_assignee_to_verify_again() {
    let h = hub();
    let (code, master_id, master, worker_id, worker) = setup_room(&h);
    h.create_software_tasks(&master, &[software_task("deep")])
        .unwrap();
    let task = h.room_tasks(&code).unwrap()[0].tasks[0].id;
    assert!(verified_software_task(&h, &worker, task).contains("waiting on provider"));

    h.remove_member(worker_id).unwrap();

    assert_eq!(task_members(&h), vec![master_id]);
    let (evidence, reviews, completions): (String, i64, i64) = h
        .conn()
        .query_row(
            "SELECT evidence,
                    (SELECT count(*) FROM software_reviews WHERE task_id = ?1),
                    (SELECT count(*) FROM harness_completions WHERE task_id = ?1)
             FROM software_task_checks WHERE task_id = ?1",
            [task],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap();
    assert_eq!((evidence.as_str(), reviews, completions), ("{}", 0, 0));
}

#[test]
fn removing_the_last_member_cancels_its_tasks() {
    let h = hub();
    let (_, master, worker, _) = assigned_worker(&h, "Code");

    h.remove_member(master).unwrap();
    assert_eq!(task_status(&h, 1), "queued");
    h.remove_member(worker).unwrap();

    assert_eq!(task_status(&h, 1), "cancelled");
}

#[test]
fn a_handoff_logs_ids_without_task_text() {
    crate::keep_debug_callsites_enabled();
    let h = hub();
    let (_, _, worker, _) = assigned_worker(&h, "Code");
    let capture = tempfile::NamedTempFile::new().unwrap();
    let subscriber = tracing_subscriber::fmt()
        .with_ansi(false)
        .with_max_level(tracing::Level::DEBUG)
        .with_writer(capture.reopen().unwrap())
        .finish();

    tracing::subscriber::with_default(subscriber, || h.remove_member(worker).unwrap());

    let log = std::fs::read_to_string(capture.path()).unwrap();
    let line = log
        .lines()
        .find(|line| line.contains("Handed off task of a removed member"))
        .unwrap();
    for field in ["task=1", "previous_member=", "member=", "keeps_wait=false"] {
        assert!(line.contains(field), "{field}: {line}");
    }
    assert!(!line.contains("Work"), "{line}");
}

fn shown(h: &Hub, room: &str, task: usize) -> serde_json::Value {
    serde_json::to_value(&h.room_tasks(room).unwrap()[0].tasks[task]).unwrap()
}

fn set_quota(h: &Hub, member: i64, until: i64) {
    h.conn()
        .execute(
            "UPDATE members SET quota_until = ?2 WHERE id = ?1",
            params![member, until],
        )
        .unwrap();
}

fn in_one_hour() -> i64 {
    chrono::Utc::now().timestamp() + 3600
}

/// The worker's running turn on task 1, so it can report a wait.
fn running_turn(h: &Hub, worker: i64, key: &str) -> TurnStart {
    let turn = h.turn_start(worker).unwrap();
    h.begin_task_turn(worker, &turn).unwrap();
    h.read(key).unwrap();
    turn
}

#[test]
fn a_dependency_wait_names_the_blocking_task_until_it_is_done() {
    let h = hub();
    let (room, _, key, _, _) = setup_room_with_worker(&h, "codex");
    h.create_tasks(
        &key,
        &[
            spec(Some("ui"), "Design", "Design login", None),
            spec(Some("code"), "Code", "Code login", Some(vec!["ui"])),
        ],
    )
    .unwrap();

    let view = shown(&h, &room, 1);
    assert_eq!(view["state"], "waiting_dep");
    assert_eq!(view["waiting_for"], "Design");
    assert_eq!(
        view["wait"],
        serde_json::json!({
            "kind": "dependencies",
            "tasks": [{"id": 1, "label": "Design", "title": "Design login"}],
        })
    );

    h.task_action(1, "done").unwrap();
    assert!(shown(&h, &room, 1)["wait"].is_null());
}

#[test]
fn a_wait_for_the_user_shows_the_question() {
    let h = hub();
    let (room, _, worker, key) = assigned_worker(&h, "Code");
    running_turn(&h, worker, &key);
    assert!(shown(&h, &room, 0)["wait"].is_null());

    h.update_task(&key, 1, "waiting", Some("user"), Some("Which color?"))
        .unwrap();

    let view = shown(&h, &room, 0);
    assert_eq!(view["state"], "needs_user");
    assert_eq!(
        view["wait"],
        serde_json::json!({
            "kind": "user",
            "question": "Which color?",
            "ask": {"text": "Which color?", "message_id": null},
        })
    );
}

#[test]
fn a_provider_wait_shows_the_question_and_the_quota_reset_of_who_must_answer() {
    let h = hub();
    let (room, master, worker, key) = assigned_worker(&h, "Code");
    running_turn(&h, worker, &key);
    h.update_task(
        &key,
        1,
        "waiting",
        Some("provider"),
        Some("@Claude which API?"),
    )
    .unwrap();

    let view = shown(&h, &room, 0);
    assert_eq!(view["state"], "waiting_provider");
    assert_eq!(view["waiting_for"], "Claude");
    assert_eq!(
        view["wait"],
        serde_json::json!({"kind": "provider", "question": "@Claude which API?", "retry_at": null})
    );

    let reset = in_one_hour();
    set_quota(&h, master, reset);
    assert_eq!(shown(&h, &room, 0)["wait"]["retry_at"], reset);
}

#[test]
fn a_permission_wait_points_at_the_pending_request() {
    let h = hub();
    let (room, _, worker, key) = assigned_worker(&h, "Code");
    running_turn(&h, worker, &key);
    let request = h
        .add_permission_requests(
            worker,
            &[crate::permissions::Denial {
                tool_name: "Bash".into(),
                input: serde_json::json!({"command": "cargo test"}),
            }],
        )
        .unwrap()[0];

    let view = shown(&h, &room, 0);
    assert_eq!(view["state"], "needs_user");
    assert_eq!(
        view["wait"],
        serde_json::json!({"kind": "approval", "request_id": request})
    );

    h.decide_permission(request, "once", None, None).unwrap();
    assert!(shown(&h, &room, 0)["wait"].is_null());
}

#[test]
fn a_task_held_by_quota_shows_the_reset_time_when_one_is_known() {
    let h = hub();
    let (room, _, worker, _) = assigned_worker(&h, "Code");
    assert!(shown(&h, &room, 0)["wait"].is_null());

    let reset = in_one_hour();
    set_quota(&h, worker, reset);
    assert_eq!(
        shown(&h, &room, 0)["wait"],
        serde_json::json!({"kind": "quota", "retry_at": reset})
    );

    // A limit without a reported reset is only in the recorded stage.
    h.conn()
        .execute("UPDATE members SET quota_until = NULL", [])
        .unwrap();
    h.conn()
        .execute(
            "INSERT INTO task_stage_history(task_id, stage, reason) VALUES (1, 'wait', 'quota')",
            [],
        )
        .unwrap();
    assert_eq!(
        shown(&h, &room, 0)["wait"],
        serde_json::json!({"kind": "quota", "retry_at": null})
    );
}

#[test]
fn a_failed_turn_shows_when_the_hub_tries_again() {
    let h = hub();
    let (room, _, worker, key) = assigned_worker(&h, "Code");
    end_turn(&h, worker, &key, None, Some("connection lost"));
    assert_eq!(shown(&h, &room, 0)["state"], "failed");

    let retry_at = in_one_hour();
    crate::lock_or_recover(&h.retry_until, "retry_until").insert(worker, retry_at);
    assert_eq!(
        shown(&h, &room, 0)["wait"],
        serde_json::json!({"kind": "retry", "retry_at": retry_at})
    );

    // A member that used up its attempts has no next one.
    crate::lock_or_recover(&h.retry_until, "retry_until").insert(worker, i64::MAX);
    assert!(shown(&h, &room, 0)["wait"].is_null());
}

#[test]
fn task_action_takes_only_its_four_exact_words() {
    let h = hub();
    for action in ["", "Retry", "resume", "delete"] {
        assert_eq!(
            h.task_action(1, action).unwrap_err().to_string(),
            "Action must be retry, cancel, done, or review",
            "{action}"
        );
    }
    for (action, error) in [
        ("retry", "Task #1 does not exist"),
        ("cancel", "Task #1 does not exist"),
        ("done", "Task #1 does not exist"),
        ("review", "Task #1 is not waiting for a review decision"),
    ] {
        assert_eq!(
            h.task_action(1, action).unwrap_err().to_string(),
            error,
            "{action}"
        );
    }
}

#[test]
fn retry_refuses_an_assignee_who_left_after_checking_the_task_can_be_retried() {
    // `remove_member` hands an unfinished task to someone else, so this guard is for a row that
    // still names a member who is gone. Set that directly.
    let leave = |h: &Hub, member: i64| {
        h.conn()
            .execute(
                "UPDATE members SET status = 'removed' WHERE id = ?1",
                [member],
            )
            .unwrap();
    };

    let h = hub();
    let (_, _, worker, wk) = assigned_worker(&h, "Code");
    h.update_task(&wk, 1, "blocked", None, Some("Need input"))
        .unwrap();
    leave(&h, worker);
    let error = h.task_action(1, "retry").unwrap_err().to_string();
    assert!(error.ends_with(" has left the room"), "{error}");
    assert_eq!(task_status(&h, 1), "blocked");

    // The task's own status is checked first.
    let h = hub();
    let (_, _, worker, _) = assigned_worker(&h, "Code");
    h.task_action(1, "done").unwrap();
    leave(&h, worker);
    assert_eq!(
        h.task_action(1, "retry").unwrap_err().to_string(),
        "Only failed or blocked tasks can be retried"
    );
}

#[test]
fn only_retry_ends_the_retry_wait_of_the_members_it_wakes() {
    for action in ["cancel", "done"] {
        let h = hub();
        let (_, master, _, _) = assigned_worker(&h, "Code");
        h.wake_now.lock().unwrap().clear();
        h.task_action(1, action).unwrap();
        // The Master is woken by the report, so an empty set is not for lack of anyone to wake.
        assert!(h.has_wake(master).unwrap(), "{action}");
        assert!(h.wake_now.lock().unwrap().is_empty(), "{action}");
    }
}

#[test]
fn retry_and_done_leave_the_assignees_running_turn_alone() {
    let h = hub();
    let (_, _, worker, wk) = assigned_worker(&h, "Code");
    let token = tokio_util::sync::CancellationToken::new();
    let mut running = crate::agents::RunningTurns::new();
    let (_, turn) = crate::agents::admit_agent_turn(&h, &mut running, worker, &token)
        .unwrap()
        .unwrap();
    assert_eq!(turn.exec_task_id, Some(1));
    h.agent_runs.lock().unwrap().insert(worker, token.clone());
    // The assignee reports on itself, so its turn goes on while the task can be retried.
    h.update_task(&wk, 1, "blocked", None, Some("Need input"))
        .unwrap();
    h.task_action(1, "retry").unwrap();
    assert!(!token.is_cancelled(), "retry");
    h.task_action(1, "done").unwrap();
    assert!(!token.is_cancelled(), "done");
}

#[test]
fn a_done_report_names_the_gate_that_holds_the_task() {
    for (mode, expected) in [
        ("user", "Updated task #1 to waiting on user (harness gate)"),
        ("reject", "Updated task #1 to blocked (harness gate)"),
    ] {
        let h = hub();
        let (code, _, master, _, worker) = setup_room(&h);
        let profile = harness_profile(serde_json::json!([{
            "id": "work", "label": "Design", "instructions": "Do work",
            "gates": [{"id": "mock-check", "params": {"mode": mode}}]
        }]));
        h.create_profile_tasks(&master, &profile).unwrap();
        h.dispatch_for_test(&code);
        let report = h.update_task(&worker, 1, "done", None, Some("Note"));
        assert_eq!(report.unwrap(), expected, "{mode}");
    }
}

#[test]
fn update_task_checks_the_task_the_room_the_caller_and_then_the_evidence() {
    let h = hub();
    let (_, master, _, worker) = assigned_worker(&h, "Code");
    let master = member_key(&h, master);
    let (_, _, _, outsider) = assigned_worker(&h, "Code");
    let evidence = serde_json::from_value::<
        Vec<crate::harness::profiles::software::verification::Evidence>,
    >(serde_json::json!([{"criterion": 1, "detail": "Checked"}]))
    .unwrap();
    for (key, task, state, error) in [
        (&worker, 99, "done", "Task #99 does not exist"),
        (&outsider, 1, "cancelled", "Task #1 is not in this room"),
        (&worker, 1, "cancelled", "Only the Master can cancel tasks"),
        (&master, 1, "done", "Only the assignee can set this status"),
    ] {
        let refused = h.update_task_with_evidence(key, task, state, None, None, &evidence);
        assert_eq!(refused.unwrap_err().to_string(), error);
    }
    let refused = h.update_task_with_evidence(&worker, 1, "blocked", None, None, &evidence);
    assert_eq!(
        refused.unwrap_err().to_string(),
        "Submit evidence when completing an open task"
    );
    assert_eq!(task_status(&h, 1), "queued");
}
