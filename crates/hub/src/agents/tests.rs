use super::agy_config::{add_agy_rule_at, release_turn_rules, remove_agy_rule_at};
use super::cli::parse_cli_version;
use super::prompts::{HISTORY_GUIDANCE, RESPONSE_GUIDANCE};
use super::providers::{build_command, final_reply};
use super::runner;
use super::scheduler::{apply_wake_now, note_turn_done, should_defer_code_turn};
use super::session::{handoff_due, rollover_limit_from};
use super::turn::rules_summary;
use crate::hub::{Hub, insert_event, room_id};
use crate::permissions::RoomPermissionMode;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use tokio::sync::Semaphore;
use tokio_util::sync::CancellationToken;

use super::*;

#[tokio::test]
async fn direct_user_chat_without_a_task_can_write_and_hold_the_writer_lock() {
    let dir = tempfile::tempdir().unwrap();
    let hub = Hub::new(crate::db::open_in_memory().unwrap(), "http://localhost");
    let room = hub
        .create_labels_room(
            dir.path().to_str().unwrap(),
            &[
                crate::hub::NewRoomProvider {
                    provider: "codex".into(),
                    master: true,
                    label_ids: vec![],
                    model: None,
                    effort: None,
                },
                crate::hub::NewRoomProvider {
                    provider: "claude".into(),
                    master: false,
                    label_ids: vec![],
                    model: None,
                    effort: None,
                },
            ],
        )
        .unwrap();
    let members = hub.members(&room.code).unwrap();
    let codex = members.iter().find(|m| m.app == "codex").unwrap().id;
    let claude = members.iter().find(|m| m.app == "claude_code").unwrap().id;
    hub.grant_full_access(&room.code).unwrap();
    let state = hub.room_full_access_state(&room.code).unwrap().1;
    assert!(state.active);
    assert_eq!(state.eligible_member_ids, vec![codex, claude]);
    hub.post_user(&room.code, "@Codex make the first edit")
        .unwrap();
    hub.post_user(&room.code, "@Claude make the second edit")
        .unwrap();
    let sem = Semaphore::new(2);
    let running = std::sync::Mutex::default();
    let cancel = CancellationToken::new();
    let (_permit, job, turn) = acquire_agent_turn(&hub, &sem, &running, codex, &cancel)
        .await
        .unwrap()
        .unwrap();
    assert!(turn.woken_by_user);
    assert_eq!(turn.exec_task_id, None);
    assert_eq!(job.turn_access, Some(TurnAccess::Write));
    assert!(job.can_write);
    assert_eq!(job.permission_mode, Some(RoomPermissionMode::FullAccess));
    assert_eq!(
        hub.write_policy(&hub.conn(), room.id, codex).unwrap(),
        crate::permissions::WritePolicy::Full
    );
    assert!(running.lock().unwrap()[&codex].1);
    assert!(
        acquire_agent_turn(&hub, &sem, &running, claude, &CancellationToken::new())
            .await
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn full_access_applies_to_all_eligible_writers_in_the_room() {
    let dir = tempfile::tempdir().unwrap();
    let hub = Hub::new(crate::db::open_in_memory().unwrap(), "http://localhost");
    let code_label = hub
        .list_labels()
        .unwrap()
        .into_iter()
        .find(|label| label.name == "Code")
        .unwrap()
        .id;
    let review_label = hub
        .list_labels()
        .unwrap()
        .into_iter()
        .find(|label| label.name == "Code review")
        .unwrap()
        .id;
    let room = hub
        .create_labels_room(
            dir.path().to_str().unwrap(),
            &[
                crate::hub::NewRoomProvider {
                    provider: "antigravity".into(),
                    master: true,
                    label_ids: vec![code_label],
                    model: None,
                    effort: None,
                },
                crate::hub::NewRoomProvider {
                    provider: "claude".into(),
                    master: false,
                    label_ids: vec![code_label],
                    model: None,
                    effort: None,
                },
                crate::hub::NewRoomProvider {
                    provider: "codex".into(),
                    master: false,
                    label_ids: vec![code_label, review_label],
                    model: None,
                    effort: None,
                },
            ],
        )
        .unwrap();
    let members = hub.members(&room.code).unwrap();
    let agy = members.iter().find(|m| m.app == "antigravity").unwrap().id;
    let claude = members.iter().find(|m| m.app == "claude_code").unwrap().id;
    let codex = members.iter().find(|m| m.app == "codex").unwrap().id;
    hub.grant_full_access(&room.code).unwrap();
    let state = hub.room_full_access_state(&room.code).unwrap().1;
    assert!(state.active);
    assert_eq!(state.eligible_member_ids, vec![agy, claude, codex]);
    let master = hub.agent_job(agy).unwrap().unwrap().key;
    let specs = serde_json::from_value::<Vec<crate::tasks::TaskSpec>>(json!([
        {"label":"Code","provider":"antigravity","title":"First write"},
        {"label":"Code","provider":"claude","title":"Second write"}
    ]))
    .unwrap();
    hub.create_tasks(&master, &specs).unwrap();
    hub.dispatch_for_test(&room.code);

    let sem = Semaphore::new(3);
    let running = std::sync::Mutex::new(HashMap::new());
    // A turn with neither a user chat wake nor a task stays in the base room mode.
    {
        let (_, job, turn) =
            acquire_agent_turn(&hub, &sem, &running, codex, &CancellationToken::new())
                .await
                .unwrap()
                .unwrap();
        assert_eq!(job.permission_mode, Some(RoomPermissionMode::Auto));
        assert_eq!(turn.permission_mode, Some(RoomPermissionMode::Auto));
        assert_eq!(job.turn_access, Some(TurnAccess::Read));
        assert!(!job.can_write);
        assert!(!running.lock().unwrap()[&codex].1);
    }
    // Both eligible writers receive FullAccess in the same room.
    for writer in [agy, claude] {
        let cancel = CancellationToken::new();
        let (_, job, turn) = acquire_agent_turn(&hub, &sem, &running, writer, &cancel)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(job.permission_mode, Some(RoomPermissionMode::FullAccess));
        assert_eq!(turn.permission_mode, Some(RoomPermissionMode::FullAccess));
        assert!(hub.with_full_access_turn(&job, || Ok(())).is_ok());
        if writer == agy {
            assert!(
                acquire_agent_turn(&hub, &sem, &running, claude, &cancel)
                    .await
                    .unwrap()
                    .is_none()
            );
        }
        hub.finish_full_access_turn(&job);
        running.lock().unwrap().remove(&writer);
    }
    assert!(hub.room_full_access_state(&room.code).unwrap().1.active);
}

#[tokio::test]
async fn changing_mode_or_writer_cancels_full_access_before_another_launch() {
    let dir = tempfile::tempdir().unwrap();
    let hub = Hub::new(crate::db::open_in_memory().unwrap(), "http://localhost");
    let room = hub
        .create_room("", "Revoke", dir.path().to_str(), "review")
        .unwrap();
    let writer = hub
        .launch_agent(&room.code, Provider::Codex, "Coder", None, None)
        .unwrap();
    let other = hub
        .launch_agent(&room.code, Provider::Claude, "Reviewer", None, None)
        .unwrap();
    hub.set_agent_session(writer, "session").unwrap();
    let sem = Semaphore::new(1);
    let running = std::sync::Mutex::new(HashMap::new());
    for new_writer in [None, Some(other)] {
        hub.grant_full_access(&room.code).unwrap();
        let cancel = CancellationToken::new();
        let (_, job, _) = acquire_agent_turn(&hub, &sem, &running, writer, &cancel)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(job.permission_mode, Some(RoomPermissionMode::FullAccess));
        if let Some(new_writer) = new_writer {
            hub.set_writer(&room.code, Some(new_writer)).unwrap();
            // Room grant stays active for the new eligible writer, while the displaced turn is cancelled.
            assert!(hub.room_full_access_state(&room.code).unwrap().1.active);
        } else {
            hub.set_room_permission_mode(&room.code, RoomPermissionMode::Auto)
                .unwrap();
            assert!(!hub.room_full_access_state(&room.code).unwrap().1.active);
        }
        assert!(cancel.is_cancelled());
        assert!(hub.with_full_access_turn(&job, || Ok(())).is_err());
        running.lock().unwrap().remove(&writer);
    }
    // Restarting one member cancels only its running turn without revoking the room grant.
    hub.grant_full_access(&room.code).unwrap();
    hub.restart_agent(other).unwrap();
    assert!(hub.room_full_access_state(&room.code).unwrap().1.active);
}

#[test]
fn restart_leaves_isolated_auto_but_resume_preserves_it() {
    let dir = tempfile::tempdir().unwrap();
    let hub = Hub::new(crate::db::open_in_memory().unwrap(), "http://localhost");
    let room = hub
        .create_room("", "Recovery", dir.path().to_str(), "review")
        .unwrap();
    let id = hub
        .launch_agent(&room.code, Provider::Antigravity, "Coder", None, None)
        .unwrap();
    let isolated = || {
        RoomPermissionMode::Auto.uses_isolation(
            Provider::Antigravity,
            hub.members(&room.code).unwrap()[0].isolated,
        )
    };
    hub.set_agent_session(id, "isolated:demo").unwrap();
    hub.resume_agent(id).unwrap();
    assert!(isolated());
    hub.restart_agent(id).unwrap();
    assert!(!isolated());
}

#[tokio::test]
async fn queued_turn_refreshes_mode_and_writer_access_after_its_slot_opens() {
    let dir = tempfile::tempdir().unwrap();
    let hub = Hub::new(
        crate::db::open_in_memory().unwrap(),
        "http://127.0.0.1:7777",
    );
    let code_label = hub
        .list_labels()
        .unwrap()
        .into_iter()
        .find(|label| label.writes_code)
        .unwrap()
        .id;
    let mcp = dir.path().join("mcp.json");
    runner::write_mcp_config(&mcp, 7777, "test-token").unwrap();
    let engine = AgentEngine {
        claude: None,
        antigravity: None,
        codex: Some("codex".into()),
        claude_mcp: mcp,
        timeout: Duration::from_secs(10),
    };
    for labels in [true, false] {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().to_str().unwrap();
        let (room, member, other) = if labels {
            let room = hub
                .create_labels_room(
                    path,
                    &[crate::hub::NewRoomProvider {
                        provider: "claude".into(),
                        master: true,
                        label_ids: vec![code_label],
                        model: None,
                        effort: None,
                    }],
                )
                .unwrap();
            let other = hub.members(&room.code).unwrap()[0].id;
            let member = hub
                .launch_labels_agent(&room.code, Provider::Codex, &[code_label], None, None)
                .unwrap();
            (room, member, other)
        } else {
            let room = hub
                .create_room("", "Writer test", Some(path), "review")
                .unwrap();
            let member = hub
                .launch_agent(&room.code, Provider::Codex, "Coder", None, None)
                .unwrap();
            let other = hub
                .launch_agent(&room.code, Provider::Claude, "Reviewer", None, None)
                .unwrap();
            (room, member, other)
        };
        hub.set_room_permission_mode(&room.code, RoomPermissionMode::Manual)
            .unwrap();
        let original_job = hub.agent_job(member).unwrap().unwrap();
        assert!(original_job.can_write);
        let sem = Semaphore::new(1);
        let held = sem.acquire().await.unwrap();
        let cancel = CancellationToken::new();
        let running = std::sync::Mutex::new(HashMap::from([(member, (room.id, false))]));
        if labels {
            running.lock().unwrap().insert(other, (room.id, true));
        }
        let waiting = acquire_agent_turn(&hub, &sem, &running, member, &cancel);
        tokio::pin!(waiting);
        tokio::select! {
            biased;
            _ = &mut waiting => panic!("The queued worker took an occupied slot"),
            _ = std::future::ready(()) => {}
        }
        if labels {
            hub.update_member_labels(member, &[], None, None).unwrap();
            let master = hub.agent_job(other).unwrap().unwrap().key;
            let tasks = serde_json::from_value::<Vec<crate::tasks::TaskSpec>>(json!([
                {"label":"Code review","provider":"codex","title":"Review queued changes"}
            ]))
            .unwrap();
            hub.create_tasks(&master, &tasks).unwrap();
            hub.dispatch_for_test(&room.code);
        } else {
            hub.set_writer(&room.code, Some(other)).unwrap();
        }
        hub.set_room_permission_mode(&room.code, RoomPermissionMode::Auto)
            .unwrap();
        let mention = original_job.role.replace(' ', "");
        let follow_up = hub
            .post_user(
                &room.code,
                &format!("@{mention} Proceed with the updated settings"),
            )
            .unwrap();
        drop(held);
        let (permit, job, turn) = waiting.await.unwrap().unwrap();
        assert_eq!(turn.permission_mode, Some(RoomPermissionMode::Auto));
        assert_eq!(job.permission_mode, turn.permission_mode);
        assert_eq!(turn.inbox_mark, follow_up);
        assert!(turn.woken_by_user);
        assert_eq!(turn.exec_task_id, labels.then_some(1));
        assert!(!job.can_write);
        let command = build_command(&job, &engine, &engine.claude_mcp).unwrap();
        let args: Vec<_> = command.as_std().get_args().collect();
        assert!(
            args.windows(2)
                .any(|pair| pair == ["--sandbox", "read-only"])
        );
        drop(permit);

        if labels {
            let held = sem.acquire().await.unwrap();
            let waiting = acquire_agent_turn(&hub, &sem, &running, member, &cancel);
            tokio::pin!(waiting);
            tokio::select! {
                biased;
                _ = &mut waiting => panic!("The queued worker took an occupied slot"),
                _ = std::future::ready(()) => {}
            }
            hub.update_member_labels(member, &[code_label], None, None)
                .unwrap();
            drop(held);
            let (_, job, _) = waiting.await.unwrap().unwrap();
            assert_eq!(job.turn_access, Some(TurnAccess::Read));
            assert!(!job.can_write);
            assert!(!running.lock().unwrap()[&member].1);
        }
    }
}

#[test]
fn large_session_rolls_over_with_full_context_pack() {
    let dir = tempfile::tempdir().unwrap();
    let hub = Hub::new(
        crate::db::open_in_memory().unwrap(),
        "http://127.0.0.1:7777",
    );
    let room = hub
        .create_room("", "Session", Some(dir.path().to_str().unwrap()), "review")
        .unwrap();
    let id = hub
        .launch_agent(&room.code, Provider::Claude, "Coder", None, None)
        .unwrap();
    let mut job = hub.agent_job(id).unwrap().unwrap();
    let old = job.session.clone().unwrap();
    hub.conn()
        .execute(
            "UPDATE members SET session_context_window = 1000000 WHERE id = ?1",
            [id],
        )
        .unwrap();
    // The agent has already read the initial bundle and one message.
    {
        let conn = hub.conn();
        insert_event(
            &conn,
            room_id(&conn, &room.code).unwrap(),
            "Previously read message",
        )
        .unwrap();
    }
    assert!(
        hub.read(&job.key)
            .unwrap()
            .contains("Previously read message")
    );
    // Not at the threshold: hold your shift.
    hub.note_session_size(id, SessionSize::Exact(1000)).unwrap();
    hub.note_session_size(id, SessionSize::Grew(500)).unwrap();
    assert!(!hub.roll_large_session(&mut job, 2000).unwrap());
    assert_eq!(job.session.as_deref(), Some(old.as_str()));
    // Over the threshold: new session, countdown, context packet full of information read in the previous session.
    hub.note_session_size(id, SessionSize::Grew(600)).unwrap();
    assert!(hub.roll_large_session(&mut job, 2000).unwrap());
    let new = job.session.clone().unwrap();
    assert_ne!(new, old);
    let (stored, tokens, window): (String, i64, Option<i64>) = hub
        .conn()
        .query_row(
            "SELECT cli_session_id, session_tokens, session_context_window FROM members WHERE id = ?1",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap();
    assert_eq!((stored.as_str(), tokens), (new.as_str(), 0));
    assert_eq!(window, Some(1_000_000));
    let pack = hub.read(&job.key).unwrap();
    assert!(pack.contains("## Your role"), "{pack}");
    assert!(pack.contains("Previously read message"), "{pack}");
    assert!(
        pack.contains("started a new session because the previous one grew"),
        "{pack}"
    );
    assert!(!pack.contains("Your handoff from the previous session"));
    let event = hub.messages(&room.code, 0).unwrap().pop().unwrap();
    assert_eq!(
        event.body,
        format!(
            "{} started a new session because the previous one grew to about 2k tokens. Strix restored context from the room.",
            job.label
        )
    );
    assert!(!hub.roll_large_session(&mut job, 2000).unwrap());
}

#[test]
fn near_limit_prompt_and_rollover_deliver_the_handoff_once() {
    let hub = Hub::new(
        crate::db::open_in_memory().unwrap(),
        "http://127.0.0.1:7777",
    );
    let folder = tempfile::tempdir().unwrap();
    let room = hub
        .create_room("", "Session", folder.path().to_str(), "review")
        .unwrap();
    let id = hub
        .launch_agent(&room.code, Provider::Claude, "Coder", None, None)
        .unwrap();
    let mut job = hub.agent_job(id).unwrap().unwrap();
    let limit = rollover_limit_from(Some("2000"), Some(1_000_000));

    hub.update_digest(&job.key, "Keep the existing API.")
        .unwrap();
    hub.read(&job.key).unwrap();

    for (tokens, hint) in [(1_000, false), (1_800, true)] {
        hub.note_session_size(id, SessionSize::Exact(tokens))
            .unwrap();
        assert!(!hub.roll_large_session(&mut job, limit).unwrap());
        assert_eq!(prompt(&job).contains("call hub_session_handoff"), hint);
    }
    let has_handoff = || {
        hub.conn()
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM member_handoffs WHERE member_id = ?1)",
                [id],
                |row| row.get::<_, bool>(0),
            )
            .unwrap()
    };
    hub.save_handoff(&job.key, "Plan before compaction.")
        .unwrap();
    assert!(!hub.roll_large_session(&mut job, limit).unwrap());
    assert!(!prompt(&job).contains("call hub_session_handoff"));
    assert!(has_handoff());

    hub.note_session_size(id, SessionSize::Exact(1_000))
        .unwrap();
    assert!(!hub.roll_large_session(&mut job, limit).unwrap());
    assert!(!job.handoff_due);
    assert!(!has_handoff());

    hub.note_session_size(id, SessionSize::Exact(1_800))
        .unwrap();
    assert!(!hub.roll_large_session(&mut job, limit).unwrap());
    assert!(prompt(&job).contains("call hub_session_handoff"));
    let saved = hub
        .save_handoff(&job.key, "Continue the migration.\r\n## Next step")
        .unwrap();
    assert!(
        !hub.read(&job.key)
            .unwrap()
            .contains("Continue the migration.")
    );

    hub.note_session_size(id, SessionSize::Exact(limit))
        .unwrap();
    assert!(hub.roll_large_session(&mut job, limit).unwrap());
    assert!(!job.handoff_due);
    let pack = hub.read(&job.key).unwrap();
    let digest = pack.find("## Room digest").unwrap();
    let handoff = pack
        .find("## Your handoff from the previous session")
        .unwrap();
    assert!(digest < handoff);
    assert!(pack.contains("\n>Continue the migration.\n>## Next step"));
    let through = saved
        .strip_prefix("Handoff saved through ")
        .unwrap()
        .trim_end_matches('.');
    assert!(pack.contains(&format!("written at {through}")));
    assert!(
        !hub.read(&job.key)
            .unwrap()
            .contains("Continue the migration.")
    );
    let handoffs: i64 = hub
        .conn()
        .query_row("SELECT count(*) FROM member_handoffs", [], |row| row.get(0))
        .unwrap();
    assert_eq!(handoffs, 0);
}

#[test]
fn unread_rollover_handoff_survives_the_next_admission() {
    let hub = Hub::new(
        crate::db::open_in_memory().unwrap(),
        "http://127.0.0.1:7777",
    );
    let folder = tempfile::tempdir().unwrap();
    let room = hub
        .create_room("", "Session", folder.path().to_str(), "review")
        .unwrap();
    let id = hub
        .launch_agent(&room.code, Provider::Claude, "Coder", None, None)
        .unwrap();
    let mut job = hub.agent_job(id).unwrap().unwrap();
    let limit = 2_000;
    hub.read(&job.key).unwrap();
    hub.note_session_size(id, SessionSize::Exact(1_800))
        .unwrap();
    hub.save_handoff(&job.key, "Continue the migration.")
        .unwrap();

    hub.note_session_size(id, SessionSize::Exact(limit))
        .unwrap();
    assert!(hub.roll_large_session(&mut job, limit).unwrap());

    // The replacement turn ended before reading its briefing or recording usage.
    let mut retry = hub.agent_job(id).unwrap().unwrap();
    let tokens: i64 = hub
        .conn()
        .query_row(
            "SELECT session_tokens FROM members WHERE id = ?1",
            [id],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(tokens, 0);
    assert!(!hub.roll_large_session(&mut retry, limit).unwrap());
    let has_handoff = || {
        hub.conn()
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM member_handoffs WHERE member_id = ?1)",
                [id],
                |row| row.get::<_, bool>(0),
            )
            .unwrap()
    };
    assert!(has_handoff());

    let pack = hub.read(&retry.key).unwrap();
    assert!(pack.contains("## Your handoff from the previous session"));
    assert!(pack.contains("Continue the migration."));
    assert!(!has_handoff());
    assert!(
        !hub.read(&retry.key)
            .unwrap()
            .contains("Continue the migration.")
    );
}

#[test]
fn session_handoff_threshold_uses_the_rollover_limit() {
    let limit = rollover_limit_from(Some("2000"), Some(1_000_000));
    for (tokens, due) in [
        (1_000, false),
        (1_680, false),
        (1_699, false),
        (1_700, true),
        (1_980, true),
        (2_000, false),
        (2_001, false),
    ] {
        assert_eq!(handoff_due(tokens, limit), due, "{tokens}");
    }
    assert!(handoff_due(i64::MAX - 1, i64::MAX));
}

#[test]
fn antigravity_rollover_drops_conversation() {
    let dir = tempfile::tempdir().unwrap();
    let hub = Hub::new(
        crate::db::open_in_memory().unwrap(),
        "http://127.0.0.1:7777",
    );
    let room = hub
        .create_room("", "Session", Some(dir.path().to_str().unwrap()), "review")
        .unwrap();
    let id = hub
        .launch_agent(&room.code, Provider::Antigravity, "Coder", None, None)
        .unwrap();
    hub.set_agent_session(id, "conv-1").unwrap();
    for _ in 0..3 {
        hub.note_session_size(id, SessionSize::Grew(AGY_TURN_TOKENS))
            .unwrap();
    }
    let mut job = hub.agent_job(id).unwrap().unwrap();
    assert!(
        hub.roll_large_session(&mut job, 3 * AGY_TURN_TOKENS)
            .unwrap()
    );
    assert_eq!(job.session, None);
    assert_eq!(hub.agent_job(id).unwrap().unwrap().session, None);
}

#[test]
fn restart_sends_full_context_pack() {
    let dir = tempfile::tempdir().unwrap();
    let hub = Hub::new(
        crate::db::open_in_memory().unwrap(),
        "http://127.0.0.1:7777",
    );
    let room = hub
        .create_room("", "Session", Some(dir.path().to_str().unwrap()), "review")
        .unwrap();
    let id = hub
        .launch_agent(&room.code, Provider::Claude, "Coder", None, None)
        .unwrap();
    let key = hub.agent_job(id).unwrap().unwrap().key;
    hub.read(&key).unwrap();
    assert!(!hub.read(&key).unwrap().contains("## Your role"));
    hub.save_handoff(&key, "State from the previous session.")
        .unwrap();
    hub.restart_agent(id).unwrap();
    let saved_handoff: bool = hub
        .conn()
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM member_handoffs WHERE member_id = ?1)",
            [id],
            |row| row.get(0),
        )
        .unwrap();
    assert!(!saved_handoff);
    let briefing = hub.read(&key).unwrap();
    assert!(briefing.contains("## Your role"));
    assert!(!briefing.contains("State from the previous session."));
}

#[test]
fn agent_messages_are_batched_but_user_messages_wake_now() {
    let dir = tempfile::tempdir().unwrap();
    let hub = Hub::new(
        crate::db::open_in_memory().unwrap(),
        "http://127.0.0.1:7777",
    );
    let room = hub
        .create_room("", "gom", Some(dir.path().to_str().unwrap()), "review")
        .unwrap();
    let coder = hub
        .launch_agent(&room.code, Provider::Claude, "Coder", None, None)
        .unwrap();
    let rev = hub
        .launch_agent(&room.code, Provider::Claude, "Reviewer", None, None)
        .unwrap();
    // Leave a message when you open the agent (if any) to review the message below.
    hub.conn()
        .execute("UPDATE inbox SET delivered_at = unixepoch()", [])
        .unwrap();
    let rk = hub.agent_job(rev).unwrap().unwrap().key;
    hub.post_agent(&rk, "@Coder please check this function", None)
        .unwrap();
    assert!(
        !hub.agents_with_work().unwrap().contains(&coder),
        "Agent message should wait for the batch"
    );
    assert!(hub.agents_with_work_after(0).unwrap().contains(&coder));
    // Old enough to wake up.
    hub.conn()
        .execute(
            "UPDATE messages SET created_at = created_at - ?1",
            [AGENT_BATCH_SECS],
        )
        .unwrap();
    assert!(hub.agents_with_work().unwrap().contains(&coder));
    // The trust user wakes up immediately.
    hub.conn()
        .execute("UPDATE inbox SET delivered_at = unixepoch()", [])
        .unwrap();
    hub.post_user(&room.code, "@Reviewer please review")
        .unwrap();
    assert_eq!(hub.agents_with_work().unwrap(), vec![rev]);
}

#[test]
fn failed_turn_sleeps_with_wake_error_instead_of_going_offline() {
    let dir = tempfile::tempdir().unwrap();
    let hub = Hub::new(
        crate::db::open_in_memory().unwrap(),
        "http://127.0.0.1:7777",
    );
    let room = hub
        .create_room("", "Error", Some(dir.path().to_str().unwrap()), "review")
        .unwrap();
    let id = hub
        .launch_agent(&room.code, Provider::Claude, "Coder", None, None)
        .unwrap();
    let view = |h: &Hub| {
        h.members(&room.code)
            .unwrap()
            .into_iter()
            .find(|m| m.id == id)
            .unwrap()
    };
    hub.finish_agent_turn(id, Some("Failed to authenticate"), false)
        .unwrap();
    let m = view(&hub);
    assert_eq!(m.status, "waiting");
    assert_eq!(m.wake_error.as_deref(), Some("Failed to authenticate"));
    hub.finish_agent_turn(id, None, false).unwrap();
    assert_eq!(view(&hub).wake_error, None);
    hub.finish_agent_turn(id, Some("20-minute timeout"), false)
        .unwrap();
    hub.restart_agent(id).unwrap();
    assert_eq!(view(&hub).wake_error, None);
}

#[test]
fn uuid_is_v4() {
    let u = uuid_v4();
    assert_eq!(u.len(), 36);
    assert_eq!(&u[14..15], "4");
    assert!(matches!(&u[19..20], "8" | "9" | "a" | "b"));
}

/// Hub, engine and job Claude for the MCP configuration test of the turn: `data` is the data directory
/// (with the original `claude-mcp.json`), `proj` is the project directory.
fn mcp_turn_setup(
    data: &Path,
    proj: &Path,
    claude: Option<PathBuf>,
    timeout: Duration,
) -> (Hub, AgentEngine, AgentJob) {
    let hub = Hub::new(
        crate::db::open_in_memory().unwrap(),
        "http://127.0.0.1:7777",
    );
    let room = hub
        .create_room("", "Work", Some(proj.to_str().unwrap()), "review")
        .unwrap();
    hub.set_room_permission_mode(&room.code, RoomPermissionMode::AcceptEdits)
        .unwrap();
    let id = hub
        .launch_agent(&room.code, Provider::Claude, "Coder", None, None)
        .unwrap();
    let base = data.join("claude-mcp.json");
    crate::runner::write_mcp_config(&base, 7777, "tok-bi-mat").unwrap();
    let eng = AgentEngine {
        claude,
        antigravity: None,
        codex: None,
        claude_mcp: base,
        timeout,
    };
    let job = hub.agent_job(id).unwrap().unwrap();
    (hub, eng, job)
}

/// The names of the `agent-mcp-*` files are in the data folder.
fn mcp_turn_files(data: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(data)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|n| n.starts_with("agent-mcp-"))
        .collect();
    names.sort();
    names
}

/// False `claude`: recording the path, contents and permissions of the `--mcp-config` file to `<data>/seen.*`,
/// `started`, then run `tail`.
#[cfg(unix)]
fn fake_claude_reading_mcp(data: &Path, tail: &str) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let path = data.join("claude");
    let script = format!(
        "#!/bin/sh\nset -e\ndata=${{0%/*}}\nwhile [ $# -gt 0 ]; do if [ \"$1\" = \"--mcp-config\" ]; then cfg=\"$2\"; fi; shift; done\n\
             printf '%s\\n' \"$cfg\" > \"$data/seen.path\"\ncat \"$cfg\" > \"$data/seen.json\"\nls -l \"$cfg\" | cut -c1-10 > \"$data/seen.perm\"\n\
             echo x > \"$data/started\"\ncat > /dev/null\n{tail}\n"
    );
    std::fs::write(&path, script).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    path
}

#[cfg(unix)]
async fn wait_started(data: &Path) {
    for _ in 0..200 {
        if data.join("started").exists() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("Fake Claude did not start");
}

#[tokio::test]
async fn missing_claude_cli_leaves_no_mcp_config() {
    let data = tempfile::tempdir().unwrap();
    let proj = tempfile::tempdir().unwrap();
    let (hub, eng, job) = mcp_turn_setup(data.path(), proj.path(), None, Duration::from_secs(30));
    let err = run_agent_turn(&hub, &eng, &job, CancellationToken::new())
        .await
        .unwrap_err();
    assert!(err.to_string().contains("claude"), "{err}");
    assert_eq!(mcp_turn_files(data.path()), Vec::<String>::new());
}

#[cfg(unix)]
#[tokio::test]
async fn spawn_failure_removes_mcp_config() {
    let data = tempfile::tempdir().unwrap();
    let proj = tempfile::tempdir().unwrap();
    let claude = Some(data.path().join("khong-co-claude"));
    let (hub, eng, job) = mcp_turn_setup(data.path(), proj.path(), claude, Duration::from_secs(30));
    assert!(
        run_agent_turn(&hub, &eng, &job, CancellationToken::new())
            .await
            .is_err()
    );
    assert_eq!(mcp_turn_files(data.path()), Vec::<String>::new());
}

#[cfg(unix)]
#[tokio::test]
async fn provider_lifecycle_logs_outcomes_and_exit_codes_without_output() {
    use tracing::instrument::WithSubscriber;

    crate::keep_debug_callsites_enabled();

    for (script, outcome, exit_code) in [
        (
            r#"echo '{"type":"result","is_error":false,"result":"private-result-canary"}'"#,
            "success",
            Some(0),
        ),
        ("echo private-error-canary >&2; exit 23", "error", Some(23)),
        ("exec sleep 30", "timeout", None),
        ("exec sleep 30", "cancelled", None),
    ] {
        let data = tempfile::tempdir().unwrap();
        let proj = tempfile::tempdir().unwrap();
        let claude = fake_claude_reading_mcp(data.path(), script);
        let timeout = if outcome == "timeout" {
            Duration::from_millis(600)
        } else {
            Duration::from_secs(10)
        };
        let (hub, eng, job) = mcp_turn_setup(data.path(), proj.path(), Some(claude), timeout);
        let capture = tempfile::NamedTempFile::new().unwrap();
        let subscriber = tracing_subscriber::fmt()
            .with_ansi(false)
            .with_writer(capture.reopen().unwrap())
            .finish();
        let cancel = CancellationToken::new();
        let turn = run_agent_turn(&hub, &eng, &job, cancel.clone()).with_subscriber(subscriber);
        let (result, ()) = tokio::join!(turn, async {
            if outcome == "cancelled" {
                wait_started(data.path()).await;
                cancel.cancel();
            }
        });
        assert_eq!(result.is_ok(), outcome == "success");
        let log = std::fs::read_to_string(capture.path()).unwrap();
        for marker in [
            "Agent turn started",
            "Provider process spawned",
            "pid=",
            "Agent turn finished",
            "elapsed_ms=",
        ] {
            assert!(log.contains(marker), "missing {marker} in {log}");
        }
        assert!(log.contains(&format!("outcome=\"{outcome}\"")), "{log}");
        if let Some(code) = exit_code {
            assert!(log.contains("Provider process exited"), "{log}");
            assert!(log.contains(&format!("exit_code={code}")), "{log}");
        } else {
            assert!(log.contains("exit_observed=false"), "{log}");
        }
        assert!(!log.contains("private-result-canary"));
        assert!(!log.contains("private-error-canary"));
        assert!(!log.contains("tok-bi-mat"));
    }
}

#[cfg(unix)]
#[tokio::test]
async fn mcp_config_exists_only_while_turn_runs() {
    let data = tempfile::Builder::new()
        .prefix("strix mcp ")
        .tempdir()
        .unwrap();
    let proj = tempfile::tempdir().unwrap();
    let claude = fake_claude_reading_mcp(
        data.path(),
        "echo '{\"type\":\"result\",\"is_error\":false,\"result\":\"xong\"}'",
    );
    let (hub, eng, job) = mcp_turn_setup(
        data.path(),
        proj.path(),
        Some(claude),
        Duration::from_secs(30),
    );
    let reply = run_agent_turn(&hub, &eng, &job, CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(reply.as_deref(), Some("xong"));
    // When CLI runs: the file has a token and member_key, the file owner can read it.
    let seen = std::fs::read_to_string(data.path().join("seen.json")).unwrap();
    assert!(seen.contains("Bearer tok-bi-mat"), "{seen}");
    assert!(seen.contains(&job.key), "{seen}");
    assert_eq!(
        std::fs::read_to_string(data.path().join("seen.perm"))
            .unwrap()
            .trim(),
        "-rw-------"
    );
    let used = PathBuf::from(
        std::fs::read_to_string(data.path().join("seen.path"))
            .unwrap()
            .trim(),
    );
    assert_eq!(used.parent(), Some(data.path()));
    let name = used.file_name().unwrap().to_string_lossy().into_owned();
    assert!(
        name.starts_with(&format!("agent-mcp-{}-", job.member_id)),
        "{name}"
    );
    // Turnaround: the file is deleted, the original configuration remains.
    assert!(!used.exists());
    assert_eq!(mcp_turn_files(data.path()), Vec::<String>::new());
    assert!(eng.claude_mcp.exists());
    // The two turns don't share a file name.
    assert_ne!(
        turn_mcp_path(&eng.claude_mcp, 1),
        turn_mcp_path(&eng.claude_mcp, 1)
    );
}

#[cfg(unix)]
#[tokio::test]
async fn cancelled_turn_removes_mcp_config() {
    let data = tempfile::tempdir().unwrap();
    let proj = tempfile::tempdir().unwrap();
    let claude = fake_claude_reading_mcp(data.path(), "sleep 30");
    let (hub, eng, job) = mcp_turn_setup(
        data.path(),
        proj.path(),
        Some(claude),
        Duration::from_secs(60),
    );
    let cancel = CancellationToken::new();
    let turn = run_agent_turn(&hub, &eng, &job, cancel.clone());
    let watch = async {
        wait_started(data.path()).await;
        assert_eq!(mcp_turn_files(data.path()).len(), 1);
        cancel.cancel();
    };
    let (result, ()) = tokio::join!(turn, watch);
    assert!(result.unwrap_err().to_string().contains("Cancelled"));
    assert_eq!(mcp_turn_files(data.path()), Vec::<String>::new());
}

#[cfg(unix)]
#[tokio::test]
async fn timed_out_turn_removes_mcp_config() {
    let data = tempfile::tempdir().unwrap();
    let proj = tempfile::tempdir().unwrap();
    let claude = fake_claude_reading_mcp(data.path(), "sleep 30");
    let (hub, eng, job) = mcp_turn_setup(
        data.path(),
        proj.path(),
        Some(claude),
        Duration::from_millis(600),
    );
    let err = run_agent_turn(&hub, &eng, &job, CancellationToken::new())
        .await
        .unwrap_err();
    assert!(err.to_string().contains("timeout"), "{err}");
    assert_eq!(mcp_turn_files(data.path()), Vec::<String>::new());
}

#[cfg(unix)]
#[tokio::test]
async fn waiting_for_permission_does_not_count_toward_timeout() {
    let data = tempfile::tempdir().unwrap();
    let proj = tempfile::tempdir().unwrap();
    let claude = fake_claude_reading_mcp(
        data.path(),
        r#"sleep 3
echo '{"type":"system","subtype":"init","model":"claude-opus"}'
echo '{"type":"result","is_error":false,"result":"xong","modelUsage":{"claude-opus":{"contextWindow":1000000}}}'"#,
    );
    let (hub, eng, job) = mcp_turn_setup(
        data.path(),
        proj.path(),
        Some(claude),
        Duration::from_millis(1500),
    );
    let turn = run_agent_turn(&hub, &eng, &job, CancellationToken::new());
    let answer = async {
        let a = json!({"command": "npm test"});
        let b = json!({"command": "npm run build"});
        let (a, b) = tokio::join!(
            hub.ask_permission_in_turn(&job.key, "Bash", &a, Duration::from_millis(500)),
            hub.ask_permission_in_turn(&job.key, "Bash", &b, Duration::from_millis(2500)),
        );
        assert!(a.is_ok() && b.is_ok());
    };
    let (result, ()) = tokio::join!(biased; turn, answer);
    assert_eq!(result.unwrap().as_deref(), Some("xong"));
    let window: i64 = hub
        .conn()
        .query_row(
            "SELECT session_context_window FROM members WHERE id = ?1",
            [job.member_id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(window, 1_000_000);
    let mut job = job;
    hub.note_session_size(job.member_id, SessionSize::Exact(178_000))
        .unwrap();
    assert!(
        !Hub::roll_large_session_with_limit(&hub.conn(), &mut job, |window| {
            rollover_limit_from(None, window)
        })
        .unwrap()
    );
}

#[test]
fn timeout_accepts_positive_minutes() {
    assert_eq!(turn_timeout_from(None), Duration::from_secs(3600));
    assert_eq!(turn_timeout_from(Some(" 25 ")), Duration::from_secs(1500));
    for invalid in ["0", "-1", "abc", "18446744073709551615"] {
        assert_eq!(turn_timeout_from(Some(invalid)), TURN_TIMEOUT);
    }
}

#[test]
fn rollover_limit_follows_context_window() {
    assert_eq!(rollover_limit_from(None, None), SESSION_ROLLOVER_TOKENS);
    assert_eq!(
        rollover_limit_from(None, Some(200_000)),
        SESSION_ROLLOVER_TOKENS
    );
    assert_eq!(
        rollover_limit_from(None, Some(1_000_000)),
        LARGE_SESSION_ROLLOVER_TOKENS
    );
    assert_eq!(rollover_limit_from(Some("9000"), Some(1_000_000)), 9000);
    assert_eq!(
        rollover_limit_from(Some("rac"), Some(1_000_000)),
        LARGE_SESSION_ROLLOVER_TOKENS
    );
}

#[cfg(unix)]
#[tokio::test]
async fn dropped_turn_removes_mcp_config() {
    let data = tempfile::tempdir().unwrap();
    let proj = tempfile::tempdir().unwrap();
    let claude = fake_claude_reading_mcp(data.path(), "sleep 30");
    let (hub, eng, job) = mcp_turn_setup(
        data.path(),
        proj.path(),
        Some(claude),
        Duration::from_secs(60),
    );
    {
        let turn = run_agent_turn(&hub, &eng, &job, CancellationToken::new());
        tokio::select! {
            _ = turn => panic!("Turn should still be running"),
            _ = wait_started(data.path()) => {}
        }
        // Future `turn` is left at the end of select while the process is still running.
    }
    assert_eq!(mcp_turn_files(data.path()), Vec::<String>::new());
}

#[test]
fn temp_mcp_config_is_exclusive_and_removed_on_drop() {
    let dir = tempfile::tempdir().unwrap();
    let proj = tempfile::tempdir().unwrap();
    let (_hub, eng, job) = mcp_turn_setup(dir.path(), proj.path(), None, Duration::from_secs(30));
    let path = turn_mcp_path(&eng.claude_mcp, job.member_id);
    assert_eq!(path.parent(), Some(dir.path()));
    let guard = TempMcpConfig::create(&eng.claude_mcp, path.clone(), &job).unwrap();
    assert!(path.exists());
    // The file already has is not overwritten, and the guard failed not to delete the other person's file.
    assert!(TempMcpConfig::create(&eng.claude_mcp, path.clone(), &job).is_err());
    assert!(path.exists());
    drop(guard);
    assert!(!path.exists());

    // Available files (not created by guard) retain the contents when create_new fails.
    std::fs::write(&path, "cu").unwrap();
    assert!(TempMcpConfig::create(&eng.claude_mcp, path.clone(), &job).is_err());
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "cu");
    std::fs::remove_file(&path).unwrap();

    // Root configuration corrupted: error before file creation so there is nothing left.
    std::fs::write(&eng.claude_mcp, r#"{"mcpServers":{}}"#).unwrap();
    assert!(TempMcpConfig::create(&eng.claude_mcp, path.clone(), &job).is_err());
    assert!(!path.exists());

    // The file is deleted before the guard releases: Drop without panic.
    std::fs::write(
        &eng.claude_mcp,
        r#"{"mcpServers":{"strix":{"headers":{}}}}"#,
    )
    .unwrap();
    let guard = TempMcpConfig::create(&eng.claude_mcp, path.clone(), &job).unwrap();
    std::fs::remove_file(&path).unwrap();
    drop(guard);
}

/// Run a real turn through a fake `claude.cmd`: the event is read as soon as the turn is running,
/// When the turn is over, the activity is gone.
#[cfg(windows)]
#[tokio::test]
async fn turn_streams_activity_while_running() {
    let dir = tempfile::tempdir().unwrap();
    let hub = Hub::new(
        crate::db::open_in_memory().unwrap(),
        "http://127.0.0.1:7777",
    );
    let room = hub
        .create_room("", "Flow", Some(dir.path().to_str().unwrap()), "review")
        .unwrap();
    hub.set_room_permission_mode(&room.code, RoomPermissionMode::AcceptEdits)
        .unwrap();
    let id = hub
        .launch_agent(&room.code, Provider::Claude, "Coder", None, None)
        .unwrap();
    std::fs::write(
            dir.path().join("tool.jsonl"),
            "{\"type\":\"assistant\",\"message\":{\"content\":[{\"type\":\"tool_use\",\"id\":\"t\",\"name\":\"Bash\",\"input\":{\"command\":\"npm test\"}}]}}\n",
        )
        .unwrap();
    std::fs::write(
        dir.path().join("result.jsonl"),
        "{\"type\":\"result\",\"is_error\":false,\"result\":\"xong\"}\n",
    )
    .unwrap();
    // Print the event tool, wait for the `go` file and print the results.
    let claude = dir.path().join("claude.cmd");
    std::fs::write(
            &claude,
            "@echo off\r\ntype \"%~dp0tool.jsonl\"\r\n:cho\r\nif not exist \"%~dp0go\" (ping -n 2 127.0.0.1 >nul & goto cho)\r\ntype \"%~dp0result.jsonl\"\r\n",
        )
        .unwrap();
    let mcp = dir.path().join("mcp.json");
    std::fs::write(&mcp, r#"{"mcpServers":{"strix":{"headers":{}}}}"#).unwrap();
    let eng = AgentEngine {
        claude: Some(claude),
        antigravity: None,
        codex: None,
        claude_mcp: mcp,
        timeout: Duration::from_secs(60),
    };
    let job = hub.agent_job(id).unwrap().unwrap();
    let turn = run_agent_turn(&hub, &eng, &job, CancellationToken::new());
    let watch = async {
        for _ in 0..200 {
            let m = hub.members(&room.code).unwrap().remove(0);
            if let Some(cur) = m.activity.and_then(|a| a.current) {
                std::fs::write(dir.path().join("go"), "x").unwrap();
                return Some((cur.tool, cur.detail));
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        std::fs::write(dir.path().join("go"), "x").unwrap();
        None
    };
    let (result, seen) = tokio::join!(turn, watch);
    assert_eq!(seen, Some(("Bash".to_string(), "npm test".to_string())));
    assert_eq!(result.unwrap().as_deref(), Some("xong"));
    assert!(hub.activity_view(id).is_none());
}

#[test]
fn stopped_or_resumed_turn_posts_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let hub = Hub::new(
        crate::db::open_in_memory().unwrap(),
        "http://127.0.0.1:7777",
    );
    let room = hub
        .create_room("", "Work", Some(dir.path().to_str().unwrap()), "review")
        .unwrap();
    let id = hub
        .launch_agent(&room.code, Provider::Claude, "Master", None, None)
        .unwrap();
    let turn = hub.turn_start(id).unwrap();
    let started = Instant::now();
    let count = || hub.messages(&room.code, 0).unwrap().len();
    let before = count();
    assert!(
        hub.post_reply_since(id, started, true, &turn, "a")
            .unwrap()
            .is_none()
    );
    hub.mark_resumed(id);
    assert!(
        hub.post_reply_since(id, started, false, &turn, "a")
            .unwrap()
            .is_none()
    );
    assert_eq!(count(), before);
    std::thread::sleep(Duration::from_millis(20));
    assert!(
        hub.post_reply_since(id, Instant::now(), false, &turn, "a")
            .unwrap()
            .is_some()
    );
}

#[test]
fn interrupted_antigravity_auto_turn_reports_pending_card_once() {
    let dir = tempfile::tempdir().unwrap();
    let hub = Hub::new(
        crate::db::open_in_memory().unwrap(),
        "http://127.0.0.1:7777",
    );
    let room = hub
        .create_room("", "Work", Some(dir.path().to_str().unwrap()), "review")
        .unwrap();
    let id = hub
        .launch_agent(&room.code, Provider::Antigravity, "Coder", None, None)
        .unwrap();
    hub.conn()
        .execute("UPDATE rooms SET permission_mode='auto'", [])
        .unwrap();
    let key: String = hub
        .conn()
        .query_row("SELECT session_key FROM members WHERE id=?1", [id], |r| {
            r.get(0)
        })
        .unwrap();
    hub.request_permission(&key, "Bash", "gh issue create --body-file draft.md", None)
        .unwrap();
    hub.set_agent_status(id, "working", Some(1)).unwrap();
    assert_eq!(hub.reset_interrupted_turns().unwrap(), 1);
    assert_eq!(hub.reset_interrupted_turns().unwrap(), 0);
    let messages = hub.messages(&room.code, 0).unwrap();
    assert_eq!(
        messages
            .iter()
            .filter(|m| m.body.contains("Check the permission card"))
            .count(),
        1
    );
    assert_eq!(
        hub.permission_requests(&room.code).unwrap()[0].status,
        "pending"
    );
}

#[test]
fn interrupted_turns_are_reset_on_start() {
    let dir = tempfile::tempdir().unwrap();
    let hub = Hub::new(
        crate::db::open_in_memory().unwrap(),
        "http://127.0.0.1:7777",
    );
    let room = hub
        .create_room("", "Work", Some(dir.path().to_str().unwrap()), "review")
        .unwrap();
    let id = hub
        .launch_agent(&room.code, Provider::Claude, "Coder", None, None)
        .unwrap();
    let key = hub.agent_job(id).unwrap().unwrap().key;
    let request = hub.post_user(&room.code, "status?").unwrap();
    let turn = hub.turn_start(id).unwrap();
    hub.begin_task_turn(id, &turn).unwrap();
    hub.set_agent_status(id, "working", Some(1)).unwrap();
    hub.read(&key).unwrap();
    assert_eq!(hub.reset_interrupted_turns().unwrap(), 1);
    assert_eq!(hub.members(&room.code).unwrap()[0].status, "waiting");
    assert_eq!(hub.reset_interrupted_turns().unwrap(), 0);
    let notices = || {
        hub.messages(&room.code, 0)
            .unwrap()
            .into_iter()
            .filter(|m| m.body.contains("was interrupted by a Hub restart."))
            .map(|m| m.reply_to)
            .collect::<Vec<_>>()
    };
    assert_eq!(notices(), vec![Some(request)]);

    let answered = hub.post_user(&room.code, "And the tests?").unwrap();
    let turn = hub.turn_start(id).unwrap();
    hub.begin_task_turn(id, &turn).unwrap();
    hub.set_agent_status(id, "working", Some(2)).unwrap();
    hub.read(&key).unwrap();
    hub.post_agent(&key, "The tests passed.", Some(answered))
        .unwrap();
    hub.reset_interrupted_turns().unwrap();
    assert_eq!(notices(), vec![Some(request)]);
}

#[test]
fn restart_reports_each_read_request_and_leaves_undelivered_mentions_queued() {
    let dir = tempfile::tempdir().unwrap();
    let db_path = dir.path().join("strix.db");
    let open_hub = || Hub::new(crate::db::open(&db_path).unwrap(), "http://127.0.0.1:7777");
    let hub = open_hub();
    let room = hub
        .create_labels_room(
            dir.path().to_str().unwrap(),
            &[
                crate::hub::NewRoomProvider {
                    provider: "claude".into(),
                    master: true,
                    label_ids: vec![],
                    model: None,
                    effort: None,
                },
                crate::hub::NewRoomProvider {
                    provider: "codex".into(),
                    master: false,
                    label_ids: vec![],
                    model: None,
                    effort: None,
                },
            ],
        )
        .unwrap();
    let members = hub.members(&room.code).unwrap();
    let master = members.iter().find(|m| m.app == "claude_code").unwrap().id;
    let reviewer = members.iter().find(|m| m.app == "codex").unwrap().id;
    let key = hub.agent_job(master).unwrap().unwrap().key;
    let first = hub.post_user(&room.code, "Status?").unwrap();
    let second = hub.post_user(&room.code, "@Claude Any issues?").unwrap();
    let turn = hub.turn_start(master).unwrap();
    hub.begin_task_turn(master, &turn).unwrap();
    hub.set_agent_status(master, "working", Some(1)).unwrap();
    hub.read(&key).unwrap();
    // A provider can report waiting before its process has finished.
    hub.status(&key, "waiting").unwrap();
    let mention = hub.post_user(&room.code, "@Codex Ready?").unwrap();
    drop(hub);
    let hub = open_hub();
    assert_eq!(hub.reset_interrupted_turns().unwrap(), 1);
    assert_eq!(hub.reset_interrupted_turns().unwrap(), 0);

    let linked = hub
        .messages(&room.code, 0)
        .unwrap()
        .into_iter()
        .filter(|msg| msg.body.contains("was interrupted by a Hub restart."))
        .map(|msg| msg.reply_to)
        .collect::<Vec<_>>();
    assert_eq!(linked, [Some(first), Some(second)]);
    let queued = hub.queued_requests(&room.code).unwrap();
    assert_eq!(queued.len(), 1);
    assert_eq!(
        (queued[0].member_id, queued[0].message_id),
        (reviewer, mention)
    );
}

#[test]
fn a_successful_turn_without_a_reply_posts_a_linked_notice() {
    let dir = tempfile::tempdir().unwrap();
    let hub = Hub::new(
        crate::db::open_in_memory().unwrap(),
        "http://127.0.0.1:7777",
    );
    let room = hub
        .create_room("", "Work", Some(dir.path().to_str().unwrap()), "review")
        .unwrap();
    let id = hub
        .launch_agent(&room.code, Provider::Claude, "Master", None, None)
        .unwrap();
    let key = hub.agent_job(id).unwrap().unwrap().key;
    let request = hub.post_user(&room.code, "Status?").unwrap();
    let turn = hub.turn_start(id).unwrap();
    hub.begin_task_turn(id, &turn).unwrap();
    hub.set_agent_status(id, "working", Some(1)).unwrap();
    hub.read(&key).unwrap();

    hub.finish_turn_since(id, Instant::now(), false, None)
        .unwrap();
    assert_eq!(hub.reset_interrupted_turns().unwrap(), 0);
    let notices = hub
        .messages(&room.code, 0)
        .unwrap()
        .into_iter()
        .filter(|msg| msg.body.contains("finished without a reply."))
        .map(|msg| msg.reply_to)
        .collect::<Vec<_>>();
    assert_eq!(notices, [Some(request)]);
}

#[test]
fn queued_turn_notice_posts_once_per_wait() {
    let dir = tempfile::tempdir().unwrap();
    let hub = Hub::new(
        crate::db::open_in_memory().unwrap(),
        "http://127.0.0.1:7777",
    );
    let room = hub
        .create_room("", "Work", Some(dir.path().to_str().unwrap()), "review")
        .unwrap();
    let id = hub
        .launch_agent(&room.code, Provider::Claude, "Coder", None, None)
        .unwrap();
    let count = || {
        hub.messages(&room.code, 0)
            .unwrap()
            .iter()
            .filter(|m| m.body.contains("is waiting: another agent"))
            .count()
    };
    hub.note_queued_turn(id, "Claude");
    hub.note_queued_turn(id, "Claude");
    assert_eq!(count(), 1);
    crate::lock_or_recover(&hub.queued_notice, "queued_notice").remove(&id);
    hub.note_queued_turn(id, "Claude");
    assert_eq!(count(), 2);
}

#[test]
fn interrupted_turns_also_resets_running_labels_tasks() {
    let dir = tempfile::tempdir().unwrap();
    let hub = Hub::new(
        crate::db::open_in_memory().unwrap(),
        "http://127.0.0.1:7777",
    );
    let label_id = |name: &str| -> i64 {
        hub.conn()
            .query_row("SELECT id FROM labels WHERE name = ?1", [name], |r| {
                r.get(0)
            })
            .unwrap()
    };
    let room = hub
        .create_labels_room(
            dir.path().to_str().unwrap(),
            &[
                crate::hub::NewRoomProvider {
                    provider: "claude".into(),
                    master: true,
                    label_ids: vec![label_id("Planning")],
                    model: None,
                    effort: None,
                },
                crate::hub::NewRoomProvider {
                    provider: "antigravity".into(),
                    master: false,
                    label_ids: vec![label_id("Design")],
                    model: None,
                    effort: None,
                },
            ],
        )
        .unwrap();
    let ms = hub.members(&room.code).unwrap();
    let claude = ms.iter().find(|m| m.label == "Claude").unwrap().id;
    let agy = ms.iter().find(|m| m.label == "Antigravity").unwrap().id;
    let ck = hub.agent_job(claude).unwrap().unwrap().key;
    let ak = hub.agent_job(agy).unwrap().unwrap().key;
    hub.read(&ck).unwrap();
    hub.read(&ak).unwrap();
    hub.create_tasks(
        &ck,
        &[crate::tasks::TaskSpec {
            ref_id: None,
            label: "Design".into(),
            provider: None,
            title: "Interrupted task".into(),
            brief: None,
            after: None,
        }],
    )
    .unwrap();
    hub.dispatch_for_test(&room.code);

    let t = hub.turn_start(agy).unwrap();
    hub.begin_task_turn(agy, &t).unwrap();
    hub.read(&ak).unwrap();
    hub.set_agent_status(agy, "working", Some(42)).unwrap();
    assert_eq!(
        hub.room_tasks(&room.code).unwrap()[0].tasks[0].state,
        "running"
    );
    assert!(!hub.has_wake(agy).unwrap());

    assert_eq!(hub.reset_interrupted_turns().unwrap(), 1);
    assert_eq!(
        hub.members(&room.code)
            .unwrap()
            .into_iter()
            .find(|m| m.id == agy)
            .unwrap()
            .status,
        "waiting"
    );
    assert_eq!(
        hub.room_tasks(&room.code).unwrap()[0].tasks[0].state,
        "queued"
    );
    assert!(hub.has_wake(agy).unwrap());

    // Check that SaveTaskActivityGuard records activity before ActivityGuard is deleted.
    let t2 = hub.turn_start(agy).unwrap();
    hub.begin_task_turn(agy, &t2).unwrap();
    {
        let _activity = hub.begin_activity(agy);
        let _save = SaveTaskActivityGuard {
            hub: &hub,
            room_id: hub.room_info(&room.code).unwrap().id,
            member_id: agy,
        };
        hub.plan(&ak, &[("Design the interface".into(), "done".into())])
            .unwrap();
        hub.note_agent_output(
                agy,
                br#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"1","name":"Write","input":{"file_path":"a.html"}}]}}"#,
            );
        hub.note_agent_output(
                agy,
                br#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"1","content":"ok"}]}}"#,
            );
    }
    assert!(hub.activity_view(agy).is_none());
    let task = &hub.room_tasks(&room.code).unwrap()[0].tasks[0];
    assert_eq!(task.tool_count, 1);
    assert_eq!(task.steps.len(), 1);
    assert_eq!(task.tools.len(), 1);
}

#[test]
fn merges_agy_config_without_losing_entries() {
    let mut mcp = json!({"mcpServers": {"github": {"command": "gh-mcp"}}});
    assert!(merge_agy_mcp(&mut mcp, 7777, "t1"));
    assert_eq!(mcp["mcpServers"]["strix"]["disabled"], false);
    assert!(!merge_agy_mcp(&mut mcp, 7777, "t1"));
    assert_eq!(mcp["mcpServers"]["github"]["command"], "gh-mcp");
    mcp["mcpServers"]["strix"]["disabled"] = json!(true);
    assert!(merge_agy_mcp(&mut mcp, 7777, "t1"));
    assert_eq!(mcp["mcpServers"]["strix"]["disabled"], false);
    assert!(merge_agy_mcp(&mut mcp, 7777, "t2"));
    let mut st = json!({"permissions": {"allow": ["command(git)"]}, "theme": "dark"});
    assert!(merge_agy_permissions(&mut st));
    assert!(!merge_agy_permissions(&mut st));
    assert_eq!(
        st["permissions"]["allow"],
        json!(["command(git)", "mcp(strix/*)"])
    );
    assert_eq!(st["theme"], "dark");
}

#[test]
fn edits_files_with_backup_and_skips_jsonc() {
    let dir = tempfile::tempdir().unwrap();
    ensure_agy_config(dir.path(), 7777, "tok").unwrap();
    let mcp = dir.path().join(".gemini/config/mcp_config.json");
    let v: Value = serde_json::from_slice(&std::fs::read(&mcp).unwrap()).unwrap();
    assert_eq!(
        v["mcpServers"]["strix"]["serverUrl"],
        "http://127.0.0.1:7777/mcp"
    );
    assert_eq!(v["mcpServers"]["strix"]["disabled"], false);
    ensure_agy_config(dir.path(), 7777, "tok2").unwrap();
    assert!(mcp.with_extension("json.strix-bak").exists());
    let st = dir.path().join(".gemini/antigravity-cli/settings.json");
    std::fs::write(&st, "{ // comment\n }").unwrap();
    assert!(ensure_agy_config(dir.path(), 7777, "tok2").is_err());
    assert_eq!(std::fs::read_to_string(&st).unwrap(), "{ // comment\n }");
}

#[test]
fn parses_claude_auth_status() {
    let on = br#"{"loggedIn":true,"authMethod":"claude.ai","loginExpiresAt":"2027-01-06T14:28:33.323Z","email":"a@b.c"}"#;
    assert_eq!(
        super::parse_claude_auth_status(on),
        Some(super::AuthStatus {
            logged_in: true,
            expires_at: Some("2027-01-06T14:28:33.323Z".into()),
        })
    );
    let off = br#"{"loggedIn":false,"authMethod":"none"}"#;
    assert_eq!(
        super::parse_claude_auth_status(off),
        Some(super::AuthStatus {
            logged_in: false,
            expires_at: None,
        })
    );
    assert_eq!(super::parse_claude_auth_status(b"Not logged in"), None);
    assert_eq!(
        super::parse_claude_auth_status(br#"{"authMethod":"x"}"#),
        None
    );
}

#[test]
fn agy_checks_turn_off_the_self_updater() {
    let cmd = super::cli::agy_check_command(Path::new("agy"));
    let value = cmd
        .as_std()
        .get_envs()
        .find(|(name, _)| *name == "AGY_CLI_DISABLE_AUTO_UPDATE")
        .and_then(|(_, value)| value);
    // `agy` 1.6.1 still starts the updater when the value is `1`.
    assert_eq!(value, Some(std::ffi::OsStr::new("true")));
}

#[test]
fn parses_agy_models_auth_status() {
    let models = vec!["gemini-4-neon-high".to_string()];
    assert_eq!(
        super::parse_agy_models_auth(true, b"gemini-4-neon-high", b"", &models),
        Some(super::AuthStatus {
            logged_in: true,
            expires_at: None,
        })
    );
    assert_eq!(
            super::parse_agy_models_auth(
                false,
                b"",
                b"Error: Please sign in to view available models. Launch the CLI without arguments to sign in.",
                &[],
            ),
            Some(super::AuthStatus {
                logged_in: false,
                expires_at: None,
            })
        );
    assert_eq!(
        super::parse_agy_models_auth(false, b"", b"network timeout", &[]),
        None
    );
    assert_eq!(super::parse_agy_models_auth(true, b"", b"", &[]), None);
}

#[test]
fn parses_model_lists() {
    let out = "Available models:\n* gemini-3.5-pro   (default)\n  gemini-3.5-flash\n  claude-sonnet-5-5\n";
    assert_eq!(
        parse_model_list(out),
        vec!["gemini-3.5-pro", "gemini-3.5-flash", "claude-sonnet-5-5"]
    );
}

#[test]
fn validates_provider_aliases_and_efforts() {
    assert_eq!(Provider::parse("claude").unwrap(), Provider::Claude);
    assert_eq!(Provider::parse("claude_code").unwrap(), Provider::Claude);
    for alias in ["antigravity", "agy", "gemini", "gemini_cli"] {
        assert_eq!(Provider::parse(alias).unwrap(), Provider::Antigravity);
    }
    let err = Provider::parse("other").unwrap_err().to_string();
    assert!(err.contains("antigravity"), "{err}");
    assert_eq!(Provider::Antigravity.app(), "antigravity");
    assert_eq!(default_models(Provider::Antigravity), vec!["default"]);
    assert!(Provider::Claude.efforts().contains(&"xhigh"));
    assert!(Provider::Antigravity.efforts().contains(&"xhigh"));
    assert!(Provider::Antigravity.efforts().contains(&"max"));
}

#[test]
fn non_writers_cannot_edit_on_their_own() {
    let dir = tempfile::tempdir().unwrap();
    let args = |job: &AgentJob| -> Vec<String> {
        let eng = AgentEngine {
            claude: Some(PathBuf::from("claude")),
            antigravity: Some(PathBuf::from("agy")),
            codex: None,
            claude_mcp: dir.path().join("mcp.json"),
            timeout: Duration::from_secs(30),
        };
        build_command(job, &eng, Path::new("agent-mcp-test.json"))
            .unwrap()
            .as_std()
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect()
    };
    let mut job = AgentJob {
        member_id: 1,
        room_id: 1,
        room_code: "abcd".into(),
        flow: "roles".into(),
        key: "mk_1".into(),
        label: "Claude Code 1".into(),
        role: "Reviewer".into(),
        labels: Vec::new(),
        is_master: false,
        provider: Provider::Claude,
        model: None,
        effort: None,
        session: None,
        folder: dir.path().to_path_buf(),
        mode: "review".into(),
        permission_mode: None,
        turn_access: None,
        can_write: false,
        turn_rules: Vec::new(),
        handoff_due: false,
        claude_rules: Vec::new(),
    };
    // Every time I fix it, I ask the Hub.
    let a = args(&job);
    assert!(
        a.windows(2).any(|w| w == ["--permission-mode", "default"]),
        "{a:?}"
    );
    assert!(!a.iter().any(|x| x == "--disallowedTools"));
    assert!(prompt(&job).contains("not the designated writer"));
    // The filtered file editing rule does not come with (except .strix/), other rules remain.
    job.claude_rules = vec![
        "Edit(src/main.rs)".into(),
        "Write".into(),
        "Write(.strix/canvas/**)".into(),
        "Bash(cargo test:*)".into(),
    ];
    let a = args(&job);
    assert!(
        !a.iter().any(|x| x == "Edit(src/main.rs)" || x == "Write"),
        "{a:?}"
    );
    assert!(a.iter().any(|x| x == "Write(.strix/canvas/**)"));
    assert!(a.iter().any(|x| x == "Bash(cargo test:*)"));
    // Automatic: completely block the file repair tool.
    job.mode = "auto".into();
    let a = args(&job);
    let i = a
        .iter()
        .position(|x| x == "--disallowedTools")
        .expect("expected --disallowedTools");
    assert_eq!(&a[i + 1..i + 5], WRITE_TOOLS.map(String::from).as_slice());
    // Writer: As usual, with enough rules.
    job.can_write = true;
    assert!(args(&job).iter().any(|x| x == "Edit(src/main.rs)"));
    assert!(!args(&job).iter().any(|x| x == "--disallowedTools"));
    job.mode = "review".into();
    assert!(
        args(&job)
            .windows(2)
            .any(|w| w == ["--permission-mode", "acceptEdits"])
    );
    assert!(!prompt(&job).contains("not the designated writer"));
    // Antigravity is not the scorer: the flag as old (plan mode doesn't run commands), just a reminder.
    job.provider = Provider::Antigravity;
    job.can_write = false;
    job.mode = "auto".into();
    let a = args(&job);
    assert!(
        a.windows(2).any(|w| w == ["--mode", "accept-edits"]),
        "{a:?}"
    );
    assert!(a.iter().any(|x| x == "--dangerously-skip-permissions"));
    assert!(prompt(&job).contains("You may write only inside .strix/"));
    // Claude Automatic is not a writer: no promise of .strix.
    job.provider = Provider::Claude;
    assert!(prompt(&job).contains("including .strix/"));
    assert!(!prompt(&job).contains("You may write only inside .strix/"));
}

#[test]
fn agent_job_knows_who_may_write() {
    let dir = tempfile::tempdir().unwrap();
    let hub = Hub::new(
        crate::db::open_in_memory().unwrap(),
        "http://127.0.0.1:7777",
    );
    let room = hub
        .create_room("", "ghi", Some(dir.path().to_str().unwrap()), "review")
        .unwrap();
    let a = hub
        .launch_agent(&room.code, Provider::Claude, "Coder", None, None)
        .unwrap();
    let b = hub
        .launch_agent(&room.code, Provider::Claude, "Reviewer", None, None)
        .unwrap();
    let can = |id| hub.agent_job(id).unwrap().unwrap().can_write;
    assert!(can(a) && can(b));
    hub.set_writer(&room.code, Some(a)).unwrap();
    assert!(can(a) && !can(b));
    let ms = hub.members(&room.code).unwrap();
    assert!(ms.iter().find(|m| m.id == a).unwrap().writer);
    hub.set_writer(&room.code, None).unwrap();
    assert!(can(b));
}

#[test]
fn supports_legacy_gemini_cli_and_antigravity_rows() {
    let dir = tempfile::tempdir().unwrap();
    let hub = Hub::new(
        crate::db::open_in_memory().unwrap(),
        "http://127.0.0.1:7777",
    );
    let room = hub
        .create_room(
            "",
            "compatibility check",
            Some(dir.path().to_str().unwrap()),
            "review",
        )
        .unwrap();
    let agy_id = hub
        .launch_agent(
            &room.code,
            Provider::Antigravity,
            "Designer",
            None,
            Some("max"),
        )
        .unwrap();
    let legacy_id = hub
        .launch_agent(&room.code, Provider::Claude, "Coder", None, None)
        .unwrap();
    // Suppose the old record saved app = 'gemini_cli' in strix.db.
    hub.conn()
            .execute(
                "UPDATE members SET app = 'gemini_cli', cli_session_id = 'old-g-sess', model = 'pro' WHERE id = ?1",
                [legacy_id],
            )
            .unwrap();
    hub.post_user(&room.code, "@Designer @Coder begin").unwrap();

    let ids = hub.agents_with_work().unwrap();
    assert!(ids.contains(&agy_id));
    assert!(ids.contains(&legacy_id));

    let agy_job = hub.agent_job(agy_id).unwrap().unwrap();
    assert_eq!(agy_job.provider, Provider::Antigravity);
    assert_eq!(agy_job.session, None);

    // The Gemini CLI version and model were not taken to agy.
    let legacy_job = hub.agent_job(legacy_id).unwrap().unwrap();
    assert_eq!(legacy_job.provider, Provider::Antigravity);
    assert_eq!(legacy_job.session, None);
    assert_eq!(legacy_job.model, None);
    let app: String = hub
        .conn()
        .query_row("SELECT app FROM members WHERE id = ?1", [legacy_id], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(app, "antigravity");

    // After the transfer, the new agy session id is saved for subsequent turns.
    hub.conn()
        .execute(
            "UPDATE members SET cli_session_id = 'agy-conv' WHERE id = ?1",
            [legacy_id],
        )
        .unwrap();
    assert_eq!(
        hub.agent_job(legacy_id)
            .unwrap()
            .unwrap()
            .session
            .as_deref(),
        Some("agy-conv")
    );

    hub.restart_agent(legacy_id).unwrap();
    assert_eq!(hub.agent_job(legacy_id).unwrap().unwrap().session, None);
}

fn args_of(cmd: &tokio::process::Command) -> Vec<String> {
    cmd.as_std()
        .get_args()
        .map(|a| a.to_string_lossy().into_owned())
        .collect()
}

fn prompt_test_job() -> AgentJob {
    AgentJob {
        member_id: 1,
        room_id: 1,
        room_code: "abcd".into(),
        flow: "roles".into(),
        key: "mk_123".into(),
        label: "Claude Code 1".into(),
        role: "Coder".into(),
        labels: Vec::new(),
        is_master: false,
        provider: Provider::Claude,
        model: None,
        effort: None,
        session: None,
        folder: PathBuf::new(),
        mode: "review".into(),
        permission_mode: None,
        turn_access: None,
        can_write: true,
        turn_rules: Vec::new(),
        handoff_due: false,
        claude_rules: Vec::new(),
    }
}

#[test]
fn prompts_are_byte_stable_for_unchanged_inputs() {
    for provider in [Provider::Claude, Provider::Codex, Provider::Antigravity] {
        for flow in ["roles", "labels"] {
            let mut job = prompt_test_job();
            job.provider = provider;
            job.flow = flow.into();
            job.labels = vec!["Planning".into(), "Code".into()];
            for is_master in [false, true] {
                job.is_master = is_master;
                job.session = None;
                job.handoff_due = false;
                let expected = prompt(&job);
                assert_eq!(
                    expected.matches("hub_digest_update").count(),
                    usize::from(flow == "labels" && is_master),
                    "{provider:?} {flow}"
                );
                assert_eq!(prompt(&job), expected, "{provider:?} {flow}");
                job.session = Some("resumed-session".into());
                assert_eq!(prompt(&job), expected, "{provider:?} {flow} resumed");
                job.handoff_due = true;
                let near_limit = prompt(&job);
                assert_eq!(near_limit.matches("call hub_session_handoff").count(), 1);
                assert_eq!(prompt(&job), near_limit);
                assert_eq!(
                    near_limit.split_once("\nYour session is close").unwrap().0,
                    expected
                );
            }
        }
    }
}

#[test]
fn toggling_write_access_with_default_permissions_changes_only_the_writer_hint() {
    use super::providers::writer_hint;

    for provider in [Provider::Claude, Provider::Codex, Provider::Antigravity] {
        for flow in ["roles", "labels"] {
            let mut job = prompt_test_job();
            job.provider = provider;
            job.flow = flow.into();
            job.is_master = true;
            let writable = prompt(&job);
            job.can_write = false;
            let hint = writer_hint(&job);
            let read_only = prompt(&job);
            assert!(!hint.is_empty());
            assert_eq!(read_only.matches(hint).count(), 1, "{provider:?} {flow}");
            assert_eq!(
                read_only.replacen(hint, "", 1),
                writable,
                "{provider:?} {flow}"
            );
        }
    }
}

#[test]
fn only_a_claude_master_with_the_subagent_tool_is_told_to_delegate() {
    let mut job = prompt_test_job();
    for provider in [Provider::Claude, Provider::Codex, Provider::Antigravity] {
        job.provider = provider;
        for flow in ["roles", "labels"] {
            job.flow = flow.into();
            for is_master in [false, true] {
                job.is_master = is_master;
                for access in [TurnAccess::Read, TurnAccess::Write] {
                    job.turn_access = Some(access);
                    job.can_write = access.can_write();
                    assert_eq!(
                        prompt(&job).contains("with the Agent tool"),
                        provider == Provider::Claude
                            && flow == "labels"
                            && is_master
                            && job.can_write,
                        "{provider:?} {flow} master={is_master} {access:?}"
                    );
                }
            }
        }
    }
}

#[test]
fn permission_mode_guides_codex_writers_to_native_approvals() {
    use RoomPermissionMode::*;
    let mut job = prompt_test_job();
    job.provider = Provider::Codex;
    for flow in ["roles", "labels"] {
        job.flow = flow.into();
        for mode in [None, Some(Auto), Some(Manual), Some(AcceptEdits)] {
            job.permission_mode = mode;
            for writer in [true, false] {
                job.can_write = writer;
                let text = prompt(&job);
                let interactive = writer && matches!(mode, Some(Auto | Manual | AcceptEdits));
                assert_eq!(text.contains("native approval"), interactive);
                assert_eq!(text.contains("cannot override"), !interactive);
                assert!(!text.contains("hub_permission_request"));
            }
        }
    }
}

#[test]
fn prompts_include_shared_guidance_and_flow_specific_tools() {
    let mut job = prompt_test_job();
    for provider in [Provider::Claude, Provider::Antigravity, Provider::Codex] {
        job.provider = provider;
        for flow in ["roles", "labels"] {
            job.flow = flow.into();
            let text = prompt(&job);
            assert_eq!(
                text.matches(RESPONSE_GUIDANCE).count(),
                1,
                "{provider:?} {flow}"
            );
            assert_eq!(
                text.matches(HISTORY_GUIDANCE).count(),
                1,
                "{provider:?} {flow}"
            );
            assert_eq!(
                text.contains("hub_permission_request(member_key, tool, command, reason)"),
                provider != Provider::Codex,
            );
            assert_eq!(text.contains("hub_task_update"), flow == "labels");
        }
    }
}

#[test]
fn agent_job_carries_approved_claude_rules() {
    use crate::permissions::Denial;
    let dir = tempfile::tempdir().unwrap();
    let hub = Hub::new(
        crate::db::open_in_memory().unwrap(),
        "http://127.0.0.1:7777",
    );
    let room = hub
        .create_room(
            "",
            "Permissions",
            Some(dir.path().to_str().unwrap()),
            "review",
        )
        .unwrap();
    hub.set_room_permission_mode(&room.code, RoomPermissionMode::AcceptEdits)
        .unwrap();
    let id = hub
        .launch_agent(&room.code, Provider::Claude, "Coder", None, None)
        .unwrap();
    assert!(hub.agent_job(id).unwrap().unwrap().claude_rules.is_empty());
    let req = hub
        .add_permission_requests(
            id,
            &[Denial {
                tool_name: "Bash".into(),
                input: json!({"command": "npx tsc --noEmit"}),
            }],
        )
        .unwrap()[0];
    hub.decide_permission(req, "always", None, None).unwrap();
    let job = hub.agent_job(id).unwrap().unwrap();
    assert_eq!(job.claude_rules, vec!["Bash(npx tsc:*)".to_string()]);
    assert_eq!(job.turn_rules.len(), 1);
}

#[test]
fn once_rule_approved_during_a_turn_survives_it() {
    use crate::permissions::Denial;
    let dir = tempfile::tempdir().unwrap();
    let hub = Hub::new(
        crate::db::open_in_memory().unwrap(),
        "http://127.0.0.1:7777",
    );
    let room = hub
        .create_room(
            "",
            "Permissions",
            Some(dir.path().to_str().unwrap()),
            "review",
        )
        .unwrap();
    hub.set_room_permission_mode(&room.code, RoomPermissionMode::AcceptEdits)
        .unwrap();
    let id = hub
        .launch_agent(&room.code, Provider::Claude, "Coder", None, None)
        .unwrap();
    // The slider is set up (or running) before the user approves.
    let mut job = hub.agent_job(id).unwrap().unwrap();
    let req = hub
        .add_permission_requests(
            id,
            &[Denial {
                tool_name: "Bash".into(),
                input: json!({"command": "git add a.rs"}),
            }],
        )
        .unwrap()[0];
    hub.decide_permission(req, "once", None, None).unwrap();
    // That's it: once it doesn't take it, it's not wasted.
    release_turn_rules(&hub, &job, &[], true);
    assert_eq!(hub.turn_rules(id).unwrap().len(), 1);
    // Re-read the rule when opening the process (after waiting for the run): there are new rules.
    hub.load_turn_rules(&mut job);
    assert_eq!(job.claude_rules, vec!["Bash(git add:*)".to_string()]);
    assert_eq!(rules_summary(&job), vec![job.turn_rules[0].id]);
    // It's all over now, the drain.
    release_turn_rules(&hub, &job, &[], true);
    assert!(hub.turn_rules(id).unwrap().is_empty());
}

#[test]
fn rule_approved_and_read_mid_turn_calls_the_next_turn() {
    use crate::permissions::Denial;
    let dir = tempfile::tempdir().unwrap();
    let hub = Hub::new(
        crate::db::open_in_memory().unwrap(),
        "http://127.0.0.1:7777",
    );
    let room = hub
        .create_room(
            "",
            "Permissions",
            Some(dir.path().to_str().unwrap()),
            "review",
        )
        .unwrap();
    hub.set_room_permission_mode(&room.code, RoomPermissionMode::AcceptEdits)
        .unwrap();
    let id = hub
        .launch_agent(&room.code, Provider::Claude, "Coder", None, None)
        .unwrap();
    let key: String = hub
        .conn()
        .query_row("SELECT session_key FROM members WHERE id=?1", [id], |r| {
            r.get(0)
        })
        .unwrap();
    let deny = |cmd: &str| Denial {
        tool_name: "Bash".into(),
        input: json!({"command": cmd}),
    };
    // The slide starts like agent_loop: inbox locks, rule marks, rule readings.
    let mut job = hub.agent_job(id).unwrap().unwrap();
    let mark = hub.turn_start(id).unwrap().inbox_mark;
    let before = hub.max_rule_id().unwrap();
    hub.load_turn_rules(&mut job);
    let loaded: Vec<i64> = job.turn_rules.iter().map(|r| r.id).collect();
    // Between turns: approval, agent hub_read sees "Authorized" and stops the turn as instructed.
    let req = hub
        .add_permission_requests(id, &[deny("git add a.rs")])
        .unwrap()[0];
    hub.decide_permission(req, "always", None, None).unwrap();
    assert!(hub.read(&key).unwrap().contains("Granted permission for"));
    hub.settle_inbox(id, mark).unwrap();
    hub.set_agent_status(id, "waiting", None).unwrap();
    assert!(!hub.agents_with_work().unwrap().contains(&id));
    // After the turn: the turn rule does not bring → messages to call the next turn.
    assert!(
        hub.notify_rules_granted_mid_turn(id, before, &loaded)
            .unwrap()
    );
    assert!(hub.agents_with_work().unwrap().contains(&id));
    // There's been no further shipment.
    assert!(
        !hub.notify_rules_granted_mid_turn(id, before, &loaded)
            .unwrap()
    );

    // Sliding behind carries that rule: no more calls.
    hub.read(&key).unwrap();
    let before = hub.max_rule_id().unwrap();
    let before_load = before - 1;
    hub.load_turn_rules(&mut job);
    let loaded: Vec<i64> = job.turn_rules.iter().map(|r| r.id).collect();
    assert!(
        !hub.notify_rules_granted_mid_turn(id, before_load, &loaded)
            .unwrap()
    );
    // In the middle of a turn where the agent hasn't read the messages: the messages hasn't been delivered, call the next turn himself.
    let req = hub
        .add_permission_requests(id, &[deny("git commit -m x")])
        .unwrap()[0];
    hub.decide_permission(req, "once", None, None).unwrap();
    assert!(
        !hub.notify_rules_granted_mid_turn(id, before, &loaded)
            .unwrap()
    );
    assert!(hub.agents_with_work().unwrap().contains(&id));
}

#[test]
fn permission_denial_survives_a_turn_that_skips_read() {
    let dir = tempfile::tempdir().unwrap();
    let (hub, _, job) = mcp_turn_setup(dir.path(), dir.path(), None, TURN_TIMEOUT);
    hub.read(&job.key).unwrap();
    let request = hub
        .add_permission_requests(
            job.member_id,
            &[crate::permissions::Denial {
                tool_name: "Bash".into(),
                input: json!({"command": "npx tsc --noEmit"}),
            }],
        )
        .unwrap()[0];
    let reason = "use the installed version";
    hub.decide_permission(request, "deny", None, Some(reason))
        .unwrap();
    let turn = hub.turn_start(job.member_id).unwrap();
    hub.settle_inbox(job.member_id, turn.inbox_mark).unwrap();

    assert!(!hub.has_wake(job.member_id).unwrap());
    assert!(hub.read(&job.key).unwrap().contains(reason));
    assert!(!hub.read(&job.key).unwrap().contains(reason));
}

fn allow_of(path: &Path) -> Vec<String> {
    let v: Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
    v["permissions"]["allow"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r.as_str().unwrap().to_string())
        .collect()
}

#[test]
fn adds_and_removes_agy_rules_keeping_user_entries() {
    let dir = tempfile::tempdir().unwrap();
    let st = dir.path().join("antigravity-cli").join("settings.json");
    // File not available: new creation.
    assert!(!add_agy_rule_at(&st, "command(npx)").unwrap());
    assert_eq!(allow_of(&st), vec!["command(npx)"]);

    // There's a user rule and another item: stay the same.
    std::fs::write(
            &st,
            r#"{"theme":"dark","permissions":{"allow":["command(git)","mcp(strix/*)"],"deny":["command(rm)"]}}"#,
        )
        .unwrap();
    assert!(!add_agy_rule_at(&st, "command(npx)").unwrap());
    assert_eq!(
        allow_of(&st),
        vec!["command(git)", "mcp(strix/*)", "command(npx)"]
    );
    assert!(st.with_extension("json.strix-bak").exists());
    let v: Value = serde_json::from_slice(&std::fs::read(&st).unwrap()).unwrap();
    assert_eq!(v["theme"], "dark");
    assert_eq!(v["permissions"]["deny"], json!(["command(rm)"]));

    // Report an existing rule as preexisting and avoid adding a duplicate.
    assert!(add_agy_rule_at(&st, "command(git)").unwrap());
    assert!(add_agy_rule_at(&st, "command(npx)").unwrap());
    assert_eq!(allow_of(&st).len(), 3);

    // The bottom line: get rid of all the syntax elements, stick to the other rules.
    std::fs::write(
        &st,
        r#"{"permissions":{"allow":["command(npx)","command(git)","command(npx)"]}}"#,
    )
    .unwrap();
    remove_agy_rule_at(&st, "command(npx)").unwrap();
    assert_eq!(allow_of(&st), vec!["command(git)"]);
    // Reverse the rule that there is no: unchanged; file does not exist: no file is created.
    remove_agy_rule_at(&st, "command(zzz)").unwrap();
    assert_eq!(allow_of(&st), vec!["command(git)"]);
    let none = dir.path().join("khong-co").join("settings.json");
    remove_agy_rule_at(&none, "command(npx)").unwrap();
    assert!(!none.exists());
    assert!(add_agy_rule_at(&st, "  ").is_err());
}

#[test]
fn agy_rules_refuse_to_edit_commented_settings() {
    let dir = tempfile::tempdir().unwrap();
    let st = dir.path().join("settings.json");
    let text = "{ // comment\n \"permissions\": {\"allow\": [\"command(npx)\"]}\n }";
    std::fs::write(&st, text).unwrap();
    assert!(add_agy_rule_at(&st, "command(git)").is_err());
    assert!(remove_agy_rule_at(&st, "command(npx)").is_err());
    assert_eq!(std::fs::read_to_string(&st).unwrap(), text);
    assert!(!st.with_extension("json.strix-bak").exists());
}

#[test]
fn resume_beats_a_failed_turn_finishing_late() {
    let hub = Hub::new(
        crate::db::open_in_memory().unwrap(),
        "http://127.0.0.1:7777",
    );
    let room = hub
        .create_room("", "Restart", Some("/tmp/shop"), "review")
        .unwrap();
    let id = hub
        .launch_agent(&room.code, Provider::Claude, "Coder", None, None)
        .unwrap();
    let wake_error = |hub: &Hub| -> Option<String> {
        hub.conn()
            .query_row("SELECT wake_error FROM members WHERE id = ?1", [id], |r| {
                r.get(0)
            })
            .unwrap()
    };
    let mut cooldown = HashMap::new();

    // Normal failure: record the error and wait for the next attempt.
    let started = Instant::now();
    let err = hub
        .finish_turn_since(id, started, false, Some("limit reached".into()))
        .unwrap();
    assert!(err.is_some());
    assert!(wake_error(&hub).is_some());
    note_turn_done(&hub, &mut cooldown, id, false, started);
    assert!(cooldown.contains_key(&id));

    // Resume the waiting time for the next round.
    hub.resume_agent(id).unwrap();
    apply_wake_now(&hub, &mut cooldown);
    assert!(cooldown.is_empty());

    // Sliding starts before the Resume and then breaks (return late): no error
    // recording, no reset wait times, even if the agent round has already waited.
    let err = hub
        .finish_turn_since(id, started, false, Some("late failure".into()))
        .unwrap();
    assert!(err.is_none());
    assert!(wake_error(&hub).is_none());
    note_turn_done(&hub, &mut cooldown, id, false, started);
    assert!(cooldown.is_empty());

    // Start slips after the resume that break down are still the same as usual.
    let later = Instant::now();
    assert!(
        hub.finish_turn_since(id, later, false, Some("new failure".into()))
            .unwrap()
            .is_some()
    );
    note_turn_done(&hub, &mut cooldown, id, false, later);
    assert!(cooldown.contains_key(&id));
    hub.conn()
        .execute(
            "UPDATE members SET quota_until = unixepoch() + 5 WHERE id = ?1",
            [id],
        )
        .unwrap();
    note_turn_done(&hub, &mut cooldown, id, false, later);
    assert!(
        cooldown.is_empty(),
        "The provider reset is the only retry timer"
    );
    // It's not the fault of a stopover.
    assert!(
        hub.finish_turn_since(id, Instant::now(), true, Some("Cancelled".into()))
            .unwrap()
            .is_none()
    );
}

#[test]
fn parse_cli_version_rejects_empty_or_whitespace_output() {
    assert_eq!(parse_cli_version(b""), None);
    assert_eq!(parse_cli_version(b"   \r\n  \n"), None);
    assert_eq!(
        parse_cli_version(b"  2.1.12 (Claude Code) \r\nother line\n"),
        Some("2.1.12 (Claude Code)".to_string())
    );
}

#[tokio::test]
async fn probe_cli_at_classifies_not_found_failed_and_ready() {
    let not_found = probe_cli_at(Provider::Claude, None).await;
    assert!(matches!(not_found, CliProbe::NotFound(_)));
    assert_eq!(not_found.info().path, None);
    assert_eq!(not_found.info().version, None);

    let dir = tempfile::tempdir().unwrap();
    let missing = dir.path().join("no-such-cli");
    let failed_missing = probe_cli_at(Provider::Antigravity, Some(missing.clone())).await;
    assert!(matches!(failed_missing, CliProbe::Failed(_)));
    assert_eq!(
        failed_missing.info().path.as_deref(),
        Some(missing.to_string_lossy().as_ref())
    );
    assert_eq!(failed_missing.info().version, None);

    #[cfg(windows)]
    let (blank_cmd, ok_cmd) = {
        let blank = dir.path().join("blank-cli.cmd");
        std::fs::write(&blank, "@echo off\r\necho(   \r\n").unwrap();
        let ok = dir.path().join("ok-cli.cmd");
        std::fs::write(
                &ok,
                "@echo off\r\nif \"%1\"==\"--version\" (\r\n  echo 1.2.3\r\n  exit /b 0\r\n)\r\nexit /b 1\r\n",
            )
            .unwrap();
        (blank, ok)
    };
    #[cfg(unix)]
    let (blank_cmd, ok_cmd) = {
        use std::os::unix::fs::PermissionsExt;
        let blank = dir.path().join("blank-cli.sh");
        std::fs::write(&blank, "#!/bin/sh\necho '   '\n").unwrap();
        std::fs::set_permissions(&blank, std::fs::Permissions::from_mode(0o755)).unwrap();
        let ok = dir.path().join("ok-cli.sh");
        std::fs::write(
            &ok,
            "#!/bin/sh\nif [ \"$1\" = \"--version\" ]; then echo 1.2.3; exit 0; fi\nexit 1\n",
        )
        .unwrap();
        std::fs::set_permissions(&ok, std::fs::Permissions::from_mode(0o755)).unwrap();
        (blank, ok)
    };

    let failed_blank = probe_cli_at(Provider::Antigravity, Some(blank_cmd)).await;
    assert!(matches!(failed_blank, CliProbe::Failed(_)));
    assert_eq!(failed_blank.info().version, None);

    let ready = probe_cli_at(Provider::Antigravity, Some(ok_cmd.clone())).await;
    assert!(matches!(ready, CliProbe::Ready(_)));
    let info = ready.into_info();
    assert_eq!(info.version.as_deref(), Some("1.2.3"));
    assert_eq!(
        info.path.as_deref(),
        Some(ok_cmd.to_string_lossy().as_ref())
    );
}

#[test]
fn labels_room_agent_job_and_build_command() {
    let dir = tempfile::tempdir().unwrap();
    let hub = Hub::new(
        crate::db::open_in_memory().unwrap(),
        "http://127.0.0.1:7777",
    );
    let room = hub
        .create_room("", "Labels", Some(dir.path().to_str().unwrap()), "review")
        .unwrap();
    hub.conn()
        .execute("UPDATE rooms SET flow = 'labels' WHERE id = ?1", [room.id])
        .unwrap();
    let label_id = |name: &str| -> i64 {
        hub.conn()
            .query_row("SELECT id FROM labels WHERE name = ?1", [name], |r| {
                r.get(0)
            })
            .unwrap()
    };
    let planning_id = label_id("Planning");
    let code_id = label_id("Code");
    let design_id = label_id("Design");

    // The room with the launch_agent rejection role type label.
    let err = hub
        .launch_agent(&room.code, Provider::Claude, "Coder", None, None)
        .unwrap_err()
        .to_string();
    assert!(err.contains("Label-based rooms"), "{err}");

    // Open Claude only with the Planning label (no Code): be the first Master, no code edits.
    let claude_id = hub
        .launch_labels_agent(
            &room.code,
            Provider::Claude,
            &[planning_id],
            Some("sonnet"),
            Some("high"),
        )
        .unwrap();
    assert!(
        hub.launch_labels_agent(&room.code, Provider::Claude, &[code_id], None, None)
            .is_err()
    );
    let mut claude_job = hub.agent_job(claude_id).unwrap().unwrap();
    // The provider flag assertions exercise the legacy room workflow.
    claude_job.permission_mode = None;
    assert_eq!(claude_job.room_id, room.id);
    assert_eq!(claude_job.flow, "labels");
    assert_eq!(claude_job.label, "Claude");
    assert_eq!(claude_job.role, "Claude");
    assert_eq!(claude_job.labels, vec!["Planning"]);
    assert!(claude_job.is_master);
    assert!(!claude_job.can_write);
    assert!(claude_job.session.is_some());

    claude_job.claude_rules = vec![
        "Edit(src/main.rs)".into(),
        "Write".into(),
        "Write(.strix/canvas/**)".into(),
        "Bash(cargo test:*)".into(),
    ];
    let eng = AgentEngine {
        claude: Some(PathBuf::from("claude")),
        antigravity: Some(PathBuf::from("agy")),
        codex: None,
        claude_mcp: dir.path().join("mcp.json"),
        timeout: Duration::from_secs(30),
    };
    let args =
        args_of(&build_command(&claude_job, &eng, Path::new("agent-mcp-test.json")).unwrap());
    assert!(
        args.windows(2)
            .any(|w| w == ["--permission-mode", "default"]),
        "{args:?}"
    );
    assert!(
        !args
            .iter()
            .any(|a| a == "Edit(src/main.rs)" || a == "Write"),
        "{args:?}"
    );
    assert!(
        args.iter().any(|a| a == "Write(.strix/canvas/**)"),
        "{args:?}"
    );
    assert!(args.iter().any(|a| a == "Bash(cargo test:*)"), "{args:?}");

    let claude_prompt = prompt(&claude_job);
    assert!(claude_prompt.contains("Claude (Master)"), "{claude_prompt}");
    assert!(claude_prompt.contains("Planning"), "{claude_prompt}");
    assert!(claude_prompt.contains("@Claude"), "{claude_prompt}");
    assert!(claude_prompt.contains("@Antigravity"), "{claude_prompt}");
    assert!(
        claude_prompt
            .contains("Project writes require a write-enabled task or a direct user chat turn"),
        "{claude_prompt}"
    );
    assert!(claude_prompt.contains("hub_tasks"), "{claude_prompt}");
    assert!(claude_prompt.contains("hub_task_update"), "{claude_prompt}");
    assert!(!claude_prompt.contains("hub_handoff"), "{claude_prompt}");
    assert!(
        !claude_prompt.contains("hub_session_handoff"),
        "{claude_prompt}"
    );

    claude_job.mode = "auto".into();
    let auto_args =
        args_of(&build_command(&claude_job, &eng, Path::new("agent-mcp-test.json")).unwrap());
    assert!(
        auto_args
            .windows(2)
            .any(|w| w == ["--permission-mode", "auto"])
    );
    assert!(auto_args.iter().any(|a| a == "--disallowedTools"));

    let mut empty_labels_job = claude_job.clone();
    empty_labels_job.labels.clear();
    empty_labels_job.is_master = false;
    let empty_prompt = prompt(&empty_labels_job);
    assert!(
        empty_prompt.contains("no labels assigned"),
        "{empty_prompt}"
    );
    assert!(!empty_prompt.contains("(Master)"), "{empty_prompt}");
    assert!(!empty_prompt.contains("hub_handoff"), "{empty_prompt}");
    assert!(
        !empty_prompt.contains("hub_session_handoff"),
        "{empty_prompt}"
    );

    // Open Antigravity with the Code label and the second room for Claude with the Code.
    let agy_id = hub
        .launch_labels_agent(
            &room.code,
            Provider::Antigravity,
            &[code_id, design_id, code_id],
            Some("default"),
            None,
        )
        .unwrap();
    let agy_job = hub.agent_job(agy_id).unwrap().unwrap();
    assert_eq!(agy_job.flow, "labels");
    assert_eq!(agy_job.label, "Antigravity");
    assert_eq!(agy_job.role, "Antigravity");
    assert_eq!(agy_job.labels, vec!["Code", "Design"]);
    assert!(!agy_job.is_master);
    assert!(agy_job.can_write);
    assert_eq!(agy_job.model, None);
    assert_eq!(agy_job.session, None);

    let agy_prompt = prompt(&agy_job);
    assert!(agy_prompt.contains("Code, Design"), "{agy_prompt}");
    assert!(agy_prompt.contains("@Claude"), "{agy_prompt}");
    assert!(agy_prompt.contains("@Antigravity"), "{agy_prompt}");
    assert!(agy_prompt.contains("hub_task_update"), "{agy_prompt}");
    assert!(!agy_prompt.contains("hub_tasks"), "{agy_prompt}");
    assert!(!agy_prompt.contains("(Master)"), "{agy_prompt}");
    assert!(
        !agy_prompt.contains("during a turn for a Code task assigned to you"),
        "{agy_prompt}"
    );
    // Fallback assignment: a task outside the member's labels is still its work.
    assert!(
        agy_prompt.contains("any task the Hub assigns to you, even without its label"),
        "{agy_prompt}"
    );
    assert!(
        agy_prompt.contains("A task the Hub assigns to you is yours even without its label"),
        "{agy_prompt}"
    );
    assert!(!agy_prompt.contains("hub_handoff"), "{agy_prompt}");
    assert!(!agy_prompt.contains("hub_session_handoff"), "{agy_prompt}");

    // Claude has the Code label: acceptEdits and follow all the filing rules.
    let room2 = hub
        .create_room("", "Labels 2", Some(dir.path().to_str().unwrap()), "review")
        .unwrap();
    hub.conn()
        .execute("UPDATE rooms SET flow = 'labels' WHERE id = ?1", [room2.id])
        .unwrap();
    let c2_id = hub
        .launch_labels_agent(&room2.code, Provider::Claude, &[code_id], None, None)
        .unwrap();
    let mut c2_job = hub.agent_job(c2_id).unwrap().unwrap();
    assert!(c2_job.can_write);
    c2_job.permission_mode = None;
    c2_job.claude_rules = vec![
        "Edit(src/main.rs)".into(),
        "Write".into(),
        "Bash(cargo test:*)".into(),
    ];
    let args = args_of(&build_command(&c2_job, &eng, Path::new("agent-mcp-test.json")).unwrap());
    assert!(
        args.windows(2)
            .any(|w| w == ["--permission-mode", "acceptEdits"]),
        "{args:?}"
    );
    assert!(args.iter().any(|a| a == "Edit(src/main.rs)"), "{args:?}");
    assert!(args.iter().any(|a| a == "Write"), "{args:?}");
}

#[test]
fn should_defer_code_turn_serializes_same_room_only() {
    let make = |member_id: i64, room_id: i64, flow: &str, can_write: bool| AgentJob {
        member_id,
        room_id,
        room_code: format!("r{room_id}"),
        flow: flow.into(),
        key: format!("mk_{member_id}"),
        label: "Claude".into(),
        role: "Claude".into(),
        labels: if can_write {
            vec!["Code".into()]
        } else {
            vec!["Planning".into()]
        },
        is_master: false,
        provider: Provider::Claude,
        model: None,
        effort: None,
        session: None,
        folder: PathBuf::from("."),
        mode: "review".into(),
        permission_mode: None,
        turn_access: (flow == "labels").then_some(if can_write {
            TurnAccess::Write
        } else {
            TurnAccess::Read
        }),
        can_write,
        turn_rules: Vec::new(),
        handoff_due: false,
        claude_rules: Vec::new(),
    };
    let claude_code_r1 = make(1, 10, "labels", true);
    let agy_code_r1 = make(2, 10, "labels", true);
    let claude_read_r1 = make(3, 10, "labels", false);
    let codex_read_r1 = AgentJob {
        provider: Provider::Codex,
        ..claude_read_r1.clone()
    };
    let agy_code_r2 = make(4, 20, "labels", true);
    let roles_writer_r1 = make(5, 10, "roles", true);

    let mut running = HashMap::new();
    running.insert(1, (10, true));

    assert!(!should_defer_code_turn(&claude_code_r1, &running));
    assert!(should_defer_code_turn(&agy_code_r1, &running));
    assert!(!should_defer_code_turn(&claude_read_r1, &running));
    let agy_read_r1 = AgentJob {
        provider: Provider::Antigravity,
        ..claude_read_r1.clone()
    };
    assert!(!should_defer_code_turn(&agy_read_r1, &running));
    assert!(!should_defer_code_turn(&codex_read_r1, &running));
    assert!(!should_defer_code_turn(&agy_code_r2, &running));
    assert!(!should_defer_code_turn(&roles_writer_r1, &running));

    running.clear();
    running.insert(3, (10, false));
    running.insert(5, (10, false));
    assert!(!should_defer_code_turn(&agy_code_r1, &running));
}

#[tokio::test]
async fn missing_cli_preserves_provider_defaults_and_session_policy() {
    for (provider, models, starts_session, reads_auth) in [
        (
            Provider::Claude,
            vec!["sonnet", "opus", "haiku", "fable"],
            true,
            true,
        ),
        (Provider::Antigravity, vec!["default"], false, false),
        (Provider::Codex, vec!["default"], false, true),
    ] {
        let CliProbe::NotFound(info) = probe_cli_at(provider, None).await else {
            panic!("missing CLI was not reported for {provider:?}");
        };
        assert_eq!(info.provider, provider);
        assert_eq!(info.models, models);
        assert_eq!(info.logged_in, None);
        assert_eq!(info.login_expires_at, None);
        assert_eq!(initial_cli_session(provider).is_some(), starts_session);
        assert_eq!(provider.reads_auth_on_cache_hit(), reads_auth);
    }
}

#[test]
fn final_reply_dispatch_selects_the_provider_format() {
    for (provider, output, expected) in [
        (
            Provider::Claude,
            r#"{"type":"result","result":"claude","is_error":false}"#,
            "claude",
        ),
        (
            Provider::Antigravity,
            r#"{"status":"SUCCESS","response":"agy"}"#,
            "agy",
        ),
        (
            Provider::Codex,
            r#"{"type":"item.completed","item":{"type":"agent_message","text":"codex"}}"#,
            "codex",
        ),
    ] {
        assert_eq!(
            final_reply(provider, output.as_bytes()).as_deref(),
            Some(expected),
            "{provider:?}"
        );
    }
}

#[cfg(unix)]
#[tokio::test]
async fn failed_claude_turn_still_records_denials() {
    let data = tempfile::tempdir().unwrap();
    let proj = tempfile::tempdir().unwrap();
    let cli = fake_claude_reading_mcp(
        data.path(),
        r#"echo '{"type":"result","is_error":true,"result":"turn failed","permission_denials":[{"tool_name":"Bash","tool_input":{"command":"npm test"}}]}'
exit 1"#,
    );
    let (hub, eng, job) =
        mcp_turn_setup(data.path(), proj.path(), Some(cli), Duration::from_secs(30));
    let err = run_agent_turn(&hub, &eng, &job, CancellationToken::new())
        .await
        .unwrap_err();
    assert!(err.to_string().contains("turn failed"), "{err}");
    let cards = hub.permission_requests(&job.room_code).unwrap();
    assert_eq!(cards.len(), 1);
    assert_eq!(cards[0].command, "npm test");
    assert_eq!(cards[0].status, "pending");
}

#[tokio::test]
async fn cancelled_scheduler_drains_immediate_wakes_before_shutdown() {
    let dir = tempfile::tempdir().unwrap();
    let hub = std::sync::Arc::new(Hub::new(
        crate::db::open_in_memory().unwrap(),
        "http://localhost",
    ));
    hub.wake_now.lock().unwrap().insert(42);
    let cancel = CancellationToken::new();
    cancel.cancel();
    let engine = AgentEngine {
        claude: None,
        codex: None,
        antigravity: None,
        claude_mcp: dir.path().join("mcp.json"),
        timeout: Duration::from_secs(30),
    };
    tokio::time::timeout(
        Duration::from_secs(2),
        agent_loop(hub.clone(), engine, cancel),
    )
    .await
    .unwrap();
    assert!(hub.wake_now.lock().unwrap().is_empty());
    assert!(hub.agent_runs.lock().unwrap().is_empty());
}

#[test]
fn agent_job_reads_labels_and_roles_from_the_room_flow() {
    let dir = tempfile::tempdir().unwrap();
    let hub = Hub::new(crate::db::open_in_memory().unwrap(), "http://localhost");
    let label = |name: &str| {
        let labels = hub.list_labels().unwrap();
        labels.into_iter().find(|l| l.name == name).unwrap().id
    };
    let provider = |provider: &str, master, label_ids| crate::hub::NewRoomProvider {
        provider: provider.into(),
        master,
        label_ids,
        model: None,
        effort: None,
    };
    let room = hub
        .create_labels_room(
            dir.path().to_str().unwrap(),
            &[
                provider("claude", false, vec![label("Design")]),
                provider("codex", true, vec![label("Code"), label("Planning")]),
            ],
        )
        .unwrap();
    let members = hub.members(&room.code).unwrap();
    let id_of = |label: &str| members.iter().find(|m| m.label == label).unwrap().id;
    let job = |id| hub.snapshot_agent_job(id).unwrap();

    let master = job(id_of("Codex")).unwrap();
    // Labels follow the label table, not the order they were assigned.
    assert_eq!(master.labels, ["Planning", "Code"]);
    assert_eq!(master.role, "Codex");
    assert!(master.is_master && master.can_write);
    let member = job(id_of("Claude")).unwrap();
    assert_eq!(member.labels, ["Design"]);
    assert!(!member.is_master && !member.can_write);

    let roles = hub
        .create_room("", "Roles", Some(dir.path().to_str().unwrap()), "review")
        .unwrap();
    let architect = hub
        .launch_agent(&roles.code, Provider::Claude, "Architect", None, None)
        .unwrap();
    let architect_job = job(architect).unwrap();
    assert!(architect_job.labels.is_empty());
    assert_eq!(architect_job.role, "Architect");
    assert!(architect_job.can_write);
    hub.conn()
        .execute(
            "UPDATE members SET role_id = NULL WHERE id = ?1",
            [architect],
        )
        .unwrap();
    assert_eq!(job(architect).unwrap().role, "Observer");
    hub.conn()
        .execute(
            "UPDATE members SET status = 'removed' WHERE id = ?1",
            [architect],
        )
        .unwrap();
    assert!(job(architect).is_none());
    assert!(job(i64::MAX).is_none());
}

/// The parent test leaves this file in the temporary home it creates.
#[cfg(unix)]
const AGY_TEST_HOME_MARKER: &str = "strix-agy-rules-test-home";

/// Run the test binary again with its own HOME: the rules go to the settings file there.
#[cfg(unix)]
#[test]
fn agy_turn_rules_follow_the_settings_file() {
    let home = tempfile::tempdir().unwrap();
    std::fs::write(home.path().join(AGY_TEST_HOME_MARKER), "").unwrap();
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "agents::tests::agy_turn_rules_child"])
        .env("HOME", home.path())
        .env("STRIX_AGY_RULES_TEST", home.path())
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    // The child returned early if it never wrote the settings file.
    assert!(home.path().join(".gemini/antigravity-cli").is_dir());
}

#[cfg(unix)]
#[test]
fn agy_turn_rules_child() {
    use super::agy_config::{cleanup_once_agy_rules, write_agy_rules};
    use crate::permissions::Denial;
    let Some(test_home) = std::env::var_os("STRIX_AGY_RULES_TEST") else {
        return;
    };
    // This test overwrites the settings file. A variable set by hand must never reach the
    // user's own file, so accept only the home that the parent test created.
    let home = dirs::home_dir().unwrap();
    assert_eq!(home, Path::new(&test_home), "HOME is not the test home");
    assert!(
        home.join(AGY_TEST_HOME_MARKER).is_file(),
        "HOME was not created by the parent test"
    );
    let settings = home.join(".gemini/antigravity-cli/settings.json");
    assert!(!settings.exists(), "the test home is already in use");
    std::fs::create_dir_all(settings.parent().unwrap()).unwrap();
    let allowed = || -> Vec<String> {
        let text = std::fs::read_to_string(&settings).unwrap();
        let value: Value = serde_json::from_str(&text).unwrap();
        serde_json::from_value(value["permissions"]["allow"].clone()).unwrap()
    };
    let dir = tempfile::tempdir().unwrap();
    let hub = Hub::new(crate::db::open_in_memory().unwrap(), "http://localhost");
    let room = hub
        .create_room("", "Rules", Some(dir.path().to_str().unwrap()), "review")
        .unwrap();
    let id = hub
        .launch_agent(&room.code, Provider::Antigravity, "Coder", None, None)
        .unwrap();
    let grant = |command: &str, scope: &str| {
        let denial = Denial {
            tool_name: "Bash".into(),
            input: json!({"command": command}),
        };
        let request = hub.add_permission_requests(id, &[denial]).unwrap()[0];
        hub.decide_permission(request, scope, None, None).unwrap();
        let rules = hub.turn_rules(id).unwrap();
        rules.iter().max_by_key(|r| r.id).unwrap().rule.clone()
    };
    let load = || {
        let mut job = hub.agent_job(id).unwrap().unwrap();
        hub.load_turn_rules(&mut job);
        job
    };
    let once = grant("npx tsc", "once");
    let user_owned = grant("cargo test", "once");
    let always = grant("git add .", "always");
    let seed = json!({"permissions": {"allow": [&user_owned]}});
    std::fs::write(&settings, seed.to_string()).unwrap();

    // "Always" rules are written first.
    let job = load();
    assert_eq!(job.turn_rules.len(), 3);
    let written = write_agy_rules(&hub, &job);
    assert_eq!(written.len(), 3);
    assert_eq!(allowed(), [&user_owned, &always, &once].map(String::clone));
    assert_eq!(hub.written_once_agy_rules().unwrap().len(), 2);

    // A turn that never started keeps its one-time grants but still cleans the file.
    release_turn_rules(&hub, &job, &written, false);
    assert_eq!(allowed(), [&user_owned, &always].map(String::clone));
    assert!(hub.written_once_agy_rules().unwrap().is_empty());
    assert_eq!(hub.turn_rules(id).unwrap().len(), 3);

    // A rule that cannot be removed stays marked as written, and its grant is still used up.
    let job = load();
    let written = write_agy_rules(&hub, &job);
    std::fs::write(&settings, "not json").unwrap();
    release_turn_rules(&hub, &job, &written, true);
    let left = hub.written_once_agy_rules().unwrap();
    assert_eq!(left.len(), 1);
    assert_eq!(left[0].rule, once);
    assert_eq!(hub.turn_rules(id).unwrap().len(), 1);

    // Startup cleanup keeps the marker until the file can be edited again.
    cleanup_once_agy_rules(&hub);
    assert_eq!(hub.written_once_agy_rules().unwrap().len(), 1);
    let seed = json!({"permissions": {"allow": [&user_owned, &always, &once]}});
    std::fs::write(&settings, seed.to_string()).unwrap();
    cleanup_once_agy_rules(&hub);
    assert!(hub.written_once_agy_rules().unwrap().is_empty());
    assert_eq!(allowed(), [&user_owned, &always].map(String::clone));

    // Several failures in one turn produce one room event.
    grant("npx tsc", "once");
    std::fs::write(&settings, "not json").unwrap();
    let job = load();
    assert_eq!(job.turn_rules.len(), 2);
    assert!(write_agy_rules(&hub, &job).is_empty());
    let failures = hub
        .messages(&room.code, 0)
        .unwrap()
        .into_iter()
        .filter(|m| m.body.contains("Could not add the permission rule for"))
        .count();
    assert_eq!(failures, 1);
}

#[test]
fn queued_requests_show_busy_and_retry_until_the_message_is_read() {
    let dir = tempfile::tempdir().unwrap();
    let hub = Hub::new(
        crate::db::open_in_memory().unwrap(),
        "http://127.0.0.1:7777",
    );
    let room = hub
        .create_room("", "Work", Some(dir.path().to_str().unwrap()), "review")
        .unwrap();
    let id = hub
        .launch_agent(&room.code, Provider::Claude, "Coder", None, None)
        .unwrap();
    let key = hub.agent_job(id).unwrap().unwrap().key;
    hub.post_user(&room.code, "status?\nsecond line").unwrap();
    assert_eq!(hub.queued_requests(&room.code).unwrap()[0].reason, "queued");

    hub.note_queued_turn(id, "Claude");
    let queued = hub.queued_requests(&room.code).unwrap();
    assert_eq!(queued.len(), 1);
    assert_eq!(
        (queued[0].reason, queued[0].preview.as_str()),
        ("busy", "status?")
    );

    let later = super::scheduler::unix_now() + 60;
    crate::lock_or_recover(&hub.retry_until, "retry_until").insert(id, later);
    assert_eq!(hub.queued_requests(&room.code).unwrap()[0].reason, "retry");

    hub.stop_agent(id);
    assert_eq!(hub.queued_requests(&room.code).unwrap()[0].reason, "queued");

    hub.set_agent_status(id, "working", Some(1)).unwrap();
    assert_eq!(
        hub.queued_requests(&room.code).unwrap()[0].reason,
        "working"
    );

    hub.note_queued_turn(id, "Claude");
    hub.read(&key).unwrap();
    assert!(hub.queued_requests(&room.code).unwrap().is_empty());
}
