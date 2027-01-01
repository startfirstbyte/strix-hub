use super::*;
use crate::agents::Provider;
#[cfg(unix)]
use crate::agents::memguard::{MemoryGuard, MemoryStatus};
use crate::hub::MessageKind;
use crate::hub::RoomInfo;
use std::path::Path;
#[cfg(unix)]
use std::sync::atomic::{AtomicU64, Ordering};

mod master;
mod mode_restart;
mod write_request;

fn hub() -> Arc<Hub> {
    Arc::new(Hub::new(crate::db::open_in_memory().unwrap()))
}

/// A room on the legacy settings, where the CLIs start without a policy probe or App Server.
fn legacy_room(hub: &Hub, dir: &Path) -> RoomInfo {
    let room = hub.create_room("", "Work", dir.to_str(), "review").unwrap();
    hub.conn()
        .execute(
            "UPDATE rooms SET permission_mode = NULL WHERE id = ?1",
            [room.id],
        )
        .unwrap();
    room
}

fn engine(dir: &Path) -> AgentEngine {
    let claude_mcp = dir.join("mcp.json");
    crate::runner::write_mcp_config(&claude_mcp, 7777, "tok").unwrap();
    AgentEngine {
        claude: None,
        antigravity: None,
        // Not `None`: that runs a Codex CLI installed on this machine instead of failing at once.
        codex: Some(dir.join("no-codex")),
        claude_mcp,
        timeout: Duration::from_secs(60),
    }
}

fn events(hub: &Hub, code: &str, part: &str) -> usize {
    hub.messages(code, 0)
        .unwrap()
        .iter()
        .filter(|m| m.kind == MessageKind::Event && m.body.contains(part))
        .count()
}

#[cfg(unix)]
async fn wait_for(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
    while !done() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "Timed out waiting for {what}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[cfg(unix)]
fn fake_cli(dir: &Path, name: &str, body: &str) -> std::path::PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let path = dir.join(name);
    std::fs::write(&path, format!("#!/bin/sh\nd='{}'\n{body}\n", dir.display())).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    path
}

#[cfg(unix)]
#[tokio::test]
async fn a_queued_writer_waits_without_spinning_and_starts_when_the_active_one_ends() {
    let dir = tempfile::tempdir().unwrap();
    let hub = hub();
    // The loop reads the memory guard on every pass, so the reads bound the passes.
    let reads = Arc::new(AtomicU64::new(0));
    let counter = reads.clone();
    hub.guard_memory(MemoryGuard::new(Some(15), move || {
        counter.fetch_add(1, Ordering::SeqCst);
        Some(MemoryStatus {
            available: 90,
            total: 100,
        })
    }));
    let room = legacy_room(&hub, dir.path());
    for provider in [Provider::Claude, Provider::Codex] {
        hub.launch_test_agent(&room.code, provider, &["Code"])
            .unwrap();
    }
    // Without a session ID, Strix does not look for transcripts in the real home folder.
    hub.conn()
        .execute("UPDATE members SET cli_session_id = NULL", [])
        .unwrap();
    let engine = AgentEngine {
        claude: Some(fake_cli(
            dir.path(),
            "claude",
            "cat > /dev/null; touch \"$d/first\"; while [ ! -f \"$d/go\" ]; do sleep 0.05; done; echo '{\"is_error\":false,\"result\":\"ok\"}'",
        )),
        codex: Some(fake_cli(
            dir.path(),
            "codex",
            "cat > /dev/null; touch \"$d/second\"; echo '{\"type\":\"turn.completed\"}'",
        )),
        ..engine(dir.path())
    };
    let ct = CancellationToken::new();
    tokio::spawn(agent_loop(hub.clone(), engine, ct.clone()));
    let notice = "is waiting: another agent is editing the project";

    hub.post_user_to_write(&room.code, "@Claude edit first")
        .unwrap();
    wait_for("the first writer", || dir.path().join("first").exists()).await;
    hub.post_user_to_write(&room.code, "@Codex edit second")
        .unwrap();
    wait_for("the queued notice", || events(&hub, &room.code, notice) > 0).await;

    let before = reads.load(Ordering::SeqCst);
    tokio::time::sleep(Duration::from_secs(3)).await;
    let passes = reads.load(Ordering::SeqCst) - before;
    assert!(
        passes <= 10,
        "The scheduler read memory {passes} times in 3 s"
    );
    assert!(!dir.path().join("second").exists());

    std::fs::write(dir.path().join("go"), "").unwrap();
    wait_for("the queued writer", || dir.path().join("second").exists()).await;
    assert_eq!(events(&hub, &room.code, notice), 1);
    ct.cancel();
}

/// Virtual time only advances while the loop is idle, so the elapsed time is the wake delay.
async fn delay_until_event(hub: &Hub, code: &str, part: &str, count: usize) -> Duration {
    let start = tokio::time::Instant::now();
    while events(hub, code, part) < count {
        assert!(start.elapsed() < Duration::from_secs(30), "Timed out");
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
    start.elapsed()
}

#[tokio::test(start_paused = true)]
async fn a_user_message_and_a_resume_start_a_turn_before_the_next_tick() {
    let dir = tempfile::tempdir().unwrap();
    let hub = hub();
    let room = legacy_room(&hub, dir.path());
    let member = hub
        .launch_test_agent(&room.code, Provider::Claude, &["Code"])
        .unwrap();
    let ct = CancellationToken::new();
    tokio::spawn(agent_loop(hub.clone(), engine(dir.path()), ct.clone()));
    // Without a CLI each turn fails at once, and the failure event marks that it started.
    let failed = "could not run";
    tokio::time::sleep(Duration::from_millis(100)).await;

    hub.post_user(&room.code, "@Claude start").unwrap();
    let delay = delay_until_event(&hub, &room.code, failed, 1).await;
    assert!(delay < Duration::from_millis(100), "message: {delay:?}");

    // Resume also ends the retry wait of the failed turn.
    tokio::time::sleep(Duration::from_millis(100)).await;
    hub.resume_agent(member).unwrap();
    let delay = delay_until_event(&hub, &room.code, failed, 2).await;
    assert!(delay < Duration::from_millis(100), "resume: {delay:?}");
    ct.cancel();
}

#[test]
fn read_turns_start_while_every_write_slot_is_taken() {
    let dir = tempfile::tempdir().unwrap();
    let hub = hub();
    let room = legacy_room(&hub, dir.path());
    let member = hub
        .launch_test_agent(&room.code, Provider::Claude, &["Code"])
        .unwrap();
    let cancel = CancellationToken::new();
    let other_rooms = |writes: usize, reads: usize| -> RunningTurns {
        (0..writes + reads)
            .map(|n| (-1 - n as i64, (-1 - n as i64, n < writes)))
            .collect()
    };
    let admit =
        |running: &mut RunningTurns| admit_agent_turn(&hub, running, member, &cancel).unwrap();

    // Nothing from the user woke the member, so this turn reads.
    let mut running = other_rooms(MAX_WRITE_TURNS, 0);
    let (job, _) = admit(&mut running).expect("a read turn has its own slots");
    assert!(!job.can_write);
    assert_eq!(running[&member], (room.id, false));
    assert!(admit(&mut other_rooms(0, MAX_READ_TURNS)).is_none());

    hub.post_user_to_write(&room.code, "@Claude edit").unwrap();
    assert!(admit(&mut other_rooms(MAX_WRITE_TURNS, 0)).is_none());
    let mut running = other_rooms(MAX_WRITE_TURNS - 1, MAX_READ_TURNS);
    let (job, _) = admit(&mut running).expect("a write slot is free");
    assert!(job.can_write);
}

#[test]
fn a_stopped_turn_is_not_admitted() {
    let dir = tempfile::tempdir().unwrap();
    let hub = hub();
    let room = legacy_room(&hub, dir.path());
    let member = hub
        .launch_test_agent(&room.code, Provider::Claude, &["Code"])
        .unwrap();
    let cancel = CancellationToken::new();
    cancel.cancel();
    let mut running = RunningTurns::new();
    let admitted = admit_agent_turn(&hub, &mut running, member, &cancel).unwrap();
    assert!(admitted.is_none() && running.is_empty());
}

#[test]
fn the_longest_waiting_member_comes_first() {
    let dir = tempfile::tempdir().unwrap();
    let hub = hub();
    let room = legacy_room(&hub, dir.path());
    let [first, second] = [Provider::Claude, Provider::Codex].map(|provider| {
        hub.launch_test_agent(&room.code, provider, &["Code"])
            .unwrap()
    });
    hub.post_user(&room.code, "@Codex one").unwrap();
    hub.post_user(&room.code, "@Claude two").unwrap();
    hub.post_user(&room.code, "@Codex three").unwrap();
    assert_eq!(hub.agents_with_work().unwrap(), [second, first]);
}

#[test]
fn an_unreadable_inbox_keeps_the_queued_notice() {
    let dir = tempfile::tempdir().unwrap();
    let hub = hub();
    crate::lock_or_recover(&hub.queued_notice, "queued_notice").insert(7);
    let (done_tx, _done_rx) = tokio::sync::mpsc::unbounded_channel();
    let pass = || {
        start_ready_turns(
            &hub,
            &engine(dir.path()),
            &mut RunningTurns::new(),
            &mut HashMap::new(),
            &done_tx,
            &CancellationToken::new(),
        );
        crate::lock_or_recover(&hub.queued_notice, "queued_notice").contains(&7)
    };
    let rename = |from: &str, to: &str| {
        hub.conn()
            .execute_batch(&format!("ALTER TABLE {from} RENAME TO {to}"))
            .unwrap();
    };
    rename("inbox", "inbox_away");
    assert!(pass());
    rename("inbox_away", "inbox");
    assert!(!pass(), "a member with nothing pending is dropped");
}

#[tokio::test]
async fn a_panicking_turn_still_reports_that_it_ended() {
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let signal = DoneSignal {
        tx,
        done: TurnDone {
            member_id: 7,
            result: FAILED,
            started: Instant::now(),
            inbox_mark: 0,
        },
    };
    let turn = tokio::spawn(async move {
        let _signal = signal;
        panic!("simulated turn failure");
    });
    assert!(turn.await.is_err());
    let done = rx.recv().await.unwrap();
    assert!(done.member_id == 7 && done.result == FAILED);
}

#[cfg(unix)]
#[tokio::test]
async fn shutdown_ends_running_turns_and_leaves_them_for_the_startup_report() {
    let dir = tempfile::tempdir().unwrap();
    let hub = hub();
    let room = legacy_room(&hub, dir.path());
    let member = hub
        .launch_test_agent(&room.code, Provider::Claude, &["Code"])
        .unwrap();
    hub.conn()
        .execute("UPDATE members SET cli_session_id = NULL", [])
        .unwrap();
    let engine = AgentEngine {
        claude: Some(fake_cli(
            dir.path(),
            "claude",
            "cat > /dev/null; sleep 60 & echo $! > \"$d/pid\"; wait",
        )),
        ..engine(dir.path())
    };
    let ct = CancellationToken::new();
    let looped = tokio::spawn(agent_loop(hub.clone(), engine, ct.clone()));
    hub.post_user_to_write(&room.code, "@Claude start").unwrap();
    let saved = dir.path().join("pid");
    wait_for("the turn", || {
        std::fs::read_to_string(&saved).is_ok_and(|text| text.ends_with('\n'))
    })
    .await;
    let pid: i32 = std::fs::read_to_string(&saved)
        .unwrap()
        .trim()
        .parse()
        .unwrap();

    ct.cancel();
    looped.await.unwrap();
    // SAFETY: Signal 0 only checks whether the process exists.
    let alive = || unsafe { libc::kill(pid, 0) } == 0;
    for _ in 0..100 {
        if !alive() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(!alive(), "the turn outlived the Hub");
    let status = || hub.members(&room.code).unwrap()[0].status;
    assert_eq!(
        status(),
        crate::hub::MemberStatus::Working,
        "the next start reports the interruption"
    );
    assert_eq!(events(&hub, &room.code, "could not run"), 0);
    hub.reset_interrupted_turns().unwrap();
    assert_eq!(status(), crate::hub::MemberStatus::Waiting);
    assert_eq!(hub.agents_with_work().unwrap(), [member]);
}

#[tokio::test(start_paused = true)]
async fn repeated_failures_before_hub_read_stop_at_the_limit() {
    let dir = tempfile::tempdir().unwrap();
    let hub = hub();
    let room = legacy_room(&hub, dir.path());
    hub.launch_test_agent(&room.code, Provider::Claude, &["Code"])
        .unwrap();
    let ct = CancellationToken::new();
    tokio::spawn(agent_loop(hub.clone(), engine(dir.path()), ct.clone()));
    let failed = || events(&hub, &room.code, "could not run");
    let stopped = || events(&hub, &room.code, "stopped after 3 failed attempts");

    hub.post_user(&room.code, "@Claude start").unwrap();
    tokio::time::sleep(Duration::from_secs(30)).await;
    assert_eq!(failed(), 1);
    tokio::time::sleep(Duration::from_secs(3 * 3600)).await;
    assert_eq!((failed(), stopped()), (3, 1));
    assert_eq!(
        hub.queued_requests(&room.code).unwrap()[0].reason,
        QueueReason::Stopped
    );

    hub.post_user(&room.code, "@Claude try again").unwrap();
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(failed(), 4, "a new message starts at once");
    tokio::time::sleep(Duration::from_secs(3 * 3600)).await;
    assert_eq!((failed(), stopped()), (6, 2));
    ct.cancel();
}

/// A room where Codex used up its attempts on task `a`. Task `b` depends on it.
struct StoppedWorker {
    hub: Arc<Hub>,
    room: RoomInfo,
    master_key: String,
    worker: i64,
    task: i64,
    _dir: tempfile::TempDir,
    _loop: tokio_util::sync::DropGuard,
}

impl StoppedWorker {
    async fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let hub = hub();
        let room = legacy_room(&hub, dir.path());
        let master = hub
            .launch_test_agent(&room.code, Provider::Claude, &["Planning"])
            .unwrap();
        let worker = hub
            .launch_test_agent(&room.code, Provider::Codex, &["Code"])
            .unwrap();
        hub.set_master(&room.code, master).unwrap();
        let master_key: String = hub
            .conn()
            .query_row(
                "SELECT session_key FROM members WHERE id = ?1",
                [master],
                |r| r.get(0),
            )
            .unwrap();
        let spec = |name: &str, after: Option<Vec<String>>| crate::tasks::TaskSpec {
            ref_id: Some(name.into()),
            label: "Code".into(),
            provider: Some("codex".into()),
            title: name.into(),
            brief: None,
            after,
        };
        let specs = [spec("a", None), spec("b", Some(vec!["a".into()]))];
        hub.create_tasks(&master_key, &specs).unwrap();
        hub.dispatch_for_test(&room.code);
        let task = hub.room_tasks(&room.code).unwrap()[0].tasks[0].id;
        let ct = CancellationToken::new();
        tokio::spawn(agent_loop(hub.clone(), engine(dir.path()), ct.clone()));
        let stopped = Self {
            hub,
            room,
            master_key,
            worker,
            task,
            _dir: dir,
            _loop: ct.drop_guard(),
        };
        tokio::time::sleep(Duration::from_secs(24 * 3600)).await;
        assert_eq!(stopped.attempts(), 3, "old work never restarts the agent");
        stopped
    }

    fn attempts(&self) -> usize {
        events(&self.hub, &self.room.code, "Codex could not run")
    }
}

#[tokio::test(start_paused = true)]
async fn a_task_assigned_to_a_stopped_agent_gets_its_own_attempts() {
    let s = StoppedWorker::new().await;
    s.hub.task_action(s.task, "done").unwrap();
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(s.attempts(), 4, "the new task starts at once");
    tokio::time::sleep(Duration::from_secs(24 * 3600)).await;
    assert_eq!(s.attempts(), 6, "the new task stops at the limit too");
    assert_eq!(
        s.hub.room_tasks(&s.room.code).unwrap()[0].tasks[1].state,
        "failed"
    );
    let notice = format!("Task #{} stopped after 3 failed attempts", s.task + 1);
    assert_eq!(events(&s.hub, &s.room.code, &notice), 1);
}

#[tokio::test(start_paused = true)]
async fn a_message_from_another_agent_restarts_a_stopped_agent() {
    let s = StoppedWorker::new().await;
    s.hub
        .post_agent(&s.master_key, "@Codex the login is fixed", None)
        .unwrap();
    // The batch window compares wall-clock times, which paused tests do not advance.
    s.hub
        .conn()
        .execute("UPDATE messages SET created_at = created_at - 100", [])
        .unwrap();
    tokio::time::sleep(Duration::from_secs(24 * 3600)).await;
    assert_eq!(s.attempts(), 6);
    let stopped = events(
        &s.hub,
        &s.room.code,
        "Codex stopped after 3 failed attempts",
    );
    assert_eq!(
        stopped, 1,
        "the room hears that the message was not handled"
    );
}

#[tokio::test(start_paused = true)]
async fn a_request_forwarded_to_a_stopped_new_master_restarts_it() {
    let s = StoppedWorker::new().await;
    s.hub.post_user(&s.room.code, "Plan the next step").unwrap();
    // Codex stops after the request exists, so the request is older than its last turn.
    s.hub.task_action(s.task, "retry").unwrap();
    tokio::time::sleep(Duration::from_secs(24 * 3600)).await;
    assert_eq!(s.attempts(), 6);
    let master = s.hub.member(&s.master_key).unwrap().id;
    s.hub.remove_member(master).unwrap();
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(s.attempts(), 7);
    assert!(s.hub.agents_with_work().unwrap().contains(&s.worker));
}

/// Admits the member's turn and reads the room, as step 1 of every turn prompt does.
fn read_turn(hub: &Hub, id: i64) -> (AgentJob, TurnStart, CancellationToken, String) {
    let cancel = CancellationToken::new();
    let (job, turn) = admit_agent_turn(hub, &mut RunningTurns::new(), id, &cancel)
        .unwrap()
        .expect("turn admitted");
    let briefing = hub.read(&job.key).unwrap();
    (job, turn, cancel, briefing)
}

#[test]
fn a_failed_or_restarted_turn_redelivers_the_requests_it_read() {
    let dir = tempfile::tempdir().unwrap();
    let hub = hub();
    let room = legacy_room(&hub, dir.path());
    let claude = hub
        .launch_test_agent(&room.code, Provider::Claude, &["Planning"])
        .unwrap();
    let pending = || hub.agents_with_work_after(0).unwrap().contains(&claude);
    hub.post_user(&room.code, "please fix the upload bug")
        .unwrap();

    let started = Instant::now();
    let (job, turn, cancel, _) = read_turn(&hub, claude);
    assert!(!pending());
    let failure = Err(anyhow::anyhow!("API Error: 500"));
    finish_scheduled_turn(&hub, &job, &turn, started, &cancel, i64::MAX, &failure);
    assert!(pending());
    assert_eq!(events(&hub, &room.code, "finished without a reply"), 0);

    let started = Instant::now();
    let (job, turn, cancel, briefing) = read_turn(&hub, claude);
    assert!(briefing.contains("please fix the upload bug"), "{briefing}");
    assert!(briefing.contains("could not run"), "{briefing}");
    hub.restart_agent(claude).unwrap();
    cancel.cancel();
    let stopped = Err(anyhow::anyhow!("Cancelled"));
    finish_scheduled_turn(&hub, &job, &turn, started, &cancel, i64::MAX, &stopped);
    assert!(pending());

    let started = Instant::now();
    let (job, turn, cancel, briefing) = read_turn(&hub, claude);
    assert!(briefing.contains("please fix the upload bug"), "{briefing}");
    let done = Ok(Some("Fixed.".to_owned()));
    finish_scheduled_turn(&hub, &job, &turn, started, &cancel, i64::MAX, &done);
    assert!(!pending());
}

#[test]
fn a_stopped_turn_that_still_succeeds_keeps_its_unread_request() {
    // Restart marks the agent reopened before it cancels the turn. A Hub stop only cancels it.
    for (restarted, cancelled) in [(true, true), (true, false), (false, true)] {
        let dir = tempfile::tempdir().unwrap();
        let hub = hub();
        let room = legacy_room(&hub, dir.path());
        let claude = hub
            .launch_test_agent(&room.code, Provider::Claude, &["Planning"])
            .unwrap();
        hub.post_user(&room.code, "please fix the upload bug")
            .unwrap();
        let started = Instant::now();
        let cancel = CancellationToken::new();
        let (job, turn) = admit_agent_turn(&hub, &mut RunningTurns::new(), claude, &cancel)
            .unwrap()
            .expect("turn admitted");
        if restarted {
            hub.restart_agent(claude).unwrap();
        }
        if cancelled {
            cancel.cancel();
        }

        let done = Ok(Some("Stale answer.".to_owned()));
        finish_scheduled_turn(&hub, &job, &turn, started, &cancel, i64::MAX, &done);

        let case = format!("restarted: {restarted}, cancelled: {cancelled}");
        assert!(
            hub.agents_with_work_after(0).unwrap().contains(&claude),
            "{case}"
        );
        let posted = hub.messages(&room.code, 0).unwrap();
        assert!(
            posted.iter().all(|m| m.body != "Stale answer."),
            "{case}: the stopped turn posts no reply"
        );
    }
}

#[test]
fn removing_a_member_mid_turn_reports_the_requests_it_read_and_left_unanswered() {
    for (removes_master, replied) in [(true, false), (false, false), (true, true), (false, true)] {
        let dir = tempfile::tempdir().unwrap();
        let hub = hub();
        let room = legacy_room(&hub, dir.path());
        let claude = hub
            .launch_test_agent(&room.code, Provider::Claude, &["Planning"])
            .unwrap();
        let codex = hub
            .launch_test_agent(&room.code, Provider::Codex, &["Planning"])
            .unwrap();
        hub.set_master(&room.code, claude).unwrap();
        let (leaver, stayer, label) = if removes_master {
            (claude, codex, "Claude")
        } else {
            (codex, claude, "Codex")
        };
        let request = hub
            .post_user(&room.code, &format!("@{label} please fix the upload bug"))
            .unwrap();
        let started = Instant::now();
        let (job, turn, cancel, _) = read_turn(&hub, leaver);
        if replied {
            hub.post_agent(&job.key, "Fixed.", Some(request)).unwrap();
        }

        hub.remove_member(leaver).unwrap();
        cancel.cancel();
        let stopped = Err(anyhow::anyhow!("Cancelled"));
        finish_scheduled_turn(&hub, &job, &turn, started, &cancel, i64::MAX, &stopped);

        let case = format!("removes_master: {removes_master}, replied: {replied}");
        let notice = format!("{label} left the room before replying.");
        let noticed: Vec<Option<i64>> = hub
            .messages(&room.code, 0)
            .unwrap()
            .into_iter()
            .filter(|m| m.kind == MessageKind::Event && m.body.starts_with(&notice))
            .map(|m| m.reply_to)
            .collect();
        let expected = if replied { vec![] } else { vec![Some(request)] };
        assert_eq!(noticed, expected, "{case}");
        assert!(
            !hub.agents_with_work_after(0).unwrap().contains(&stayer),
            "{case}: nobody repeats the unfinished work"
        );
    }
}

#[test]
fn a_request_forwarded_during_the_new_masters_turn_waits_for_its_next_turn() {
    let dir = tempfile::tempdir().unwrap();
    let hub = hub();
    let room = legacy_room(&hub, dir.path());
    let claude = hub
        .launch_test_agent(&room.code, Provider::Claude, &["Planning"])
        .unwrap();
    let codex = hub
        .launch_test_agent(&room.code, Provider::Codex, &["Planning"])
        .unwrap();
    hub.set_master(&room.code, claude).unwrap();
    hub.post_user(&room.code, "please fix the upload bug")
        .unwrap();
    // Newer than the request, so the request is older than the turn's inbox mark.
    hub.post_user(&room.code, "@Codex check the logs").unwrap();
    let started = Instant::now();
    let (job, turn, cancel, briefing) = read_turn(&hub, codex);
    assert!(briefing.contains("please fix the upload bug"), "{briefing}");

    hub.remove_member(claude).unwrap();
    let done = Ok(Some("The logs are clean.".to_owned()));
    finish_scheduled_turn(&hub, &job, &turn, started, &cancel, i64::MAX, &done);

    assert!(hub.agents_with_work_after(0).unwrap().contains(&codex));
}

#[test]
fn a_final_reply_wake_raised_during_the_masters_turn_waits_for_its_next_turn() {
    let dir = tempfile::tempdir().unwrap();
    let hub = hub();
    let room = legacy_room(&hub, dir.path());
    let claude = hub
        .launch_test_agent(&room.code, Provider::Claude, &["Planning"])
        .unwrap();
    let codex = hub
        .launch_test_agent(&room.code, Provider::Codex, &["Planning"])
        .unwrap();
    hub.set_master(&room.code, codex).unwrap();
    let master_key: String = hub
        .conn()
        .query_row(
            "SELECT session_key FROM members WHERE id = ?1",
            [codex],
            |row| row.get(0),
        )
        .unwrap();
    hub.post_agent(&master_key, "@Claude check the logs", None)
        .unwrap();
    let worker_started = Instant::now();
    let (worker_job, worker_turn, worker_cancel, _) = read_turn(&hub, claude);
    // The post wakes nobody. The final reply that repeats it wakes the Master.
    hub.post_agent(&worker_job.key, "The logs are clean.", None)
        .unwrap();

    hub.post_user(&room.code, "@Codex any news?").unwrap();
    let started = Instant::now();
    let (job, turn, cancel, _) = read_turn(&hub, codex);
    let reply = Ok(Some("The logs are clean.".to_owned()));
    finish_scheduled_turn(
        &hub,
        &worker_job,
        &worker_turn,
        worker_started,
        &worker_cancel,
        i64::MAX,
        &reply,
    );
    let done = Ok(Some("Still waiting for the check.".to_owned()));
    finish_scheduled_turn(&hub, &job, &turn, started, &cancel, i64::MAX, &done);

    assert!(hub.agents_with_work_after(0).unwrap().contains(&codex));
}

#[test]
fn a_draining_turn_does_not_give_a_removed_member_its_requests_back() {
    // The second case keeps the read mark, so only the redelivery itself can refuse.
    for removed_by_the_room in [true, false] {
        let dir = tempfile::tempdir().unwrap();
        let hub = hub();
        let room = legacy_room(&hub, dir.path());
        let claude = hub
            .launch_test_agent(&room.code, Provider::Claude, &["Planning"])
            .unwrap();
        hub.post_user(&room.code, "please fix the upload bug")
            .unwrap();
        let started = Instant::now();
        let (job, turn, cancel, _) = read_turn(&hub, claude);
        hub.restart_agent(claude).unwrap();
        cancel.cancel();
        if removed_by_the_room {
            hub.remove_member(claude).unwrap();
        } else {
            hub.conn()
                .execute(
                    "UPDATE members SET status = 'removed' WHERE id = ?1",
                    [claude],
                )
                .unwrap();
        }

        let stopped = Err(anyhow::anyhow!("Cancelled"));
        finish_scheduled_turn(&hub, &job, &turn, started, &cancel, i64::MAX, &stopped);

        let undelivered: i64 = hub
            .conn()
            .query_row(
                "SELECT count(*) FROM inbox WHERE member_id = ?1 AND delivered_at IS NULL",
                [claude],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(undelivered, 0, "removed_by_the_room: {removed_by_the_room}");
    }
}

#[test]
fn revoking_full_access_does_not_run_the_turn_again() {
    // The provider can exit successfully just as the access is revoked.
    revoke_full_access_and_finish(Err(anyhow::anyhow!("Cancelled")));
    revoke_full_access_and_finish(Ok(Some("Deployed.".to_owned())));
}

fn revoke_full_access_and_finish(outcome: Result<Option<String>>) {
    let dir = tempfile::tempdir().unwrap();
    let hub = hub();
    let room = legacy_room(&hub, dir.path());
    let claude = hub
        .launch_test_agent(&room.code, Provider::Claude, &["Planning"])
        .unwrap();
    let codex = hub
        .launch_test_agent(&room.code, Provider::Codex, &["Code"])
        .unwrap();
    let key: String = hub
        .conn()
        .query_row(
            "SELECT session_key FROM members WHERE id = ?1",
            [claude],
            |row| row.get(0),
        )
        .unwrap();
    hub.create_tasks(
        &key,
        &[crate::tasks::TaskSpec {
            ref_id: None,
            label: "Code".into(),
            provider: Some("codex".into()),
            title: "deploy".into(),
            brief: None,
            after: None,
        }],
    )
    .unwrap();
    hub.dispatch_for_test(&room.code);
    hub.grant_full_access(&room.code).unwrap();

    let started = Instant::now();
    let (job, turn, cancel, _) = read_turn(&hub, codex);
    assert_eq!(job.permission_mode, Some(RoomPermissionMode::FullAccess));
    hub.clear_full_access(&room.code).unwrap();
    assert!(cancel.is_cancelled());
    finish_scheduled_turn(&hub, &job, &turn, started, &cancel, i64::MAX, &outcome);

    let state = || -> (String, Option<String>) {
        hub.conn()
            .query_row(
                "SELECT status, waiting_on FROM tasks WHERE title = 'deploy'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap()
    };
    assert_eq!(state(), ("running".into(), Some("user".into())));
    assert!(!hub.agents_with_work_after(0).unwrap().contains(&codex));
    assert_eq!(events(&hub, &room.code, "Resuming task"), 0);
    assert_eq!(events(&hub, &room.code, "send @Codex a new message"), 1);

    // The user's next message answers the wait and runs the task again.
    hub.post_user(&room.code, "@Codex continue").unwrap();
    let (_, turn, _, _) = read_turn(&hub, codex);
    assert!(turn.exec_task_id.is_some());
}

#[test]
fn rooms_on_one_working_tree_take_turns_writing() {
    let dir = tempfile::tempdir().unwrap();
    let nested = dir.path().join("nested");
    std::fs::create_dir_all(dir.path().join(".git")).unwrap();
    std::fs::create_dir_all(dir.path().join("sub")).unwrap();
    std::fs::create_dir_all(nested.join(".git")).unwrap();
    let hub = hub();
    let mut running = RunningTurns::new();
    let mut admit = |folder: &std::path::Path| {
        let room = legacy_room(&hub, folder);
        let member = hub
            .launch_test_agent(&room.code, Provider::Claude, &["Code"])
            .unwrap();
        hub.post_user_to_write(&room.code, "@Claude edit").unwrap();
        admit_agent_turn(&hub, &mut running, member, &CancellationToken::new())
            .unwrap()
            .is_some()
    };

    assert!(admit(dir.path()));
    assert!(!admit(dir.path()));
    assert!(!admit(&dir.path().join("sub")));
    assert!(
        admit(&nested),
        "a nested repository is another working tree"
    );
}

#[test]
fn a_stopped_member_does_not_restart_for_another_attempt_at_its_failed_task() {
    let dir = tempfile::tempdir().unwrap();
    let hub = hub();
    let room = legacy_room(&hub, dir.path());
    let claude = hub
        .launch_test_agent(&room.code, Provider::Claude, &["Planning"])
        .unwrap();
    let codex = hub
        .launch_test_agent(&room.code, Provider::Codex, &["Code"])
        .unwrap();
    let master_key: String = hub
        .conn()
        .query_row(
            "SELECT session_key FROM members WHERE id = ?1",
            [claude],
            |r| r.get(0),
        )
        .unwrap();
    let mut cooldown = HashMap::new();
    let fail_turn = |cooldown: &mut HashMap<i64, Cooldown>| {
        let started = Instant::now();
        let (job, turn, cancel, _) = read_turn(&hub, codex);
        let result = Err(anyhow::anyhow!("stream disconnected"));
        let result = finish_scheduled_turn(&hub, &job, &turn, started, &cancel, i64::MAX, &result);
        let done = TurnDone {
            member_id: codex,
            result,
            started,
            inbox_mark: turn.inbox_mark,
        };
        note_turn_done(&hub, cooldown, &done);
    };
    hub.post_user(&room.code, "@Codex hello").unwrap();
    fail_turn(&mut cooldown);
    fail_turn(&mut cooldown);
    let task = crate::tasks::TaskSpec {
        ref_id: None,
        label: "Code".into(),
        provider: Some("codex".into()),
        title: "Work".into(),
        brief: None,
        after: None,
    };
    hub.create_tasks(&master_key, &[task]).unwrap();
    hub.dispatch_for_test(&room.code);
    fail_turn(&mut cooldown);

    assert!(is_paused(&hub, &mut cooldown, codex));

    hub.post_agent(&master_key, "@Codex look at this instead", None)
        .unwrap();
    assert!(!is_paused(&hub, &mut cooldown, codex));
}

#[test]
fn a_request_queued_for_quota_carries_the_reset_time() {
    let dir = tempfile::tempdir().unwrap();
    let hub = hub();
    let room = legacy_room(&hub, dir.path());
    let member = hub
        .launch_test_agent(&room.code, Provider::Claude, &["Code"])
        .unwrap();
    hub.post_user(&room.code, "@Claude start").unwrap();
    let queued = || hub.queued_requests(&room.code).unwrap().remove(0);
    assert_eq!(
        (queued().reason, queued().retry_at),
        (QueueReason::Queued, None)
    );

    let reset: i64 = hub
        .conn()
        .query_row(
            "UPDATE members SET quota_until = unixepoch() + 3600 WHERE id = ?1 RETURNING quota_until",
            [member],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(
        (queued().reason, queued().retry_at),
        (QueueReason::Quota, Some(reset))
    );
}
