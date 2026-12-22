use super::*;
use crate::agents::Provider;
#[cfg(unix)]
use crate::agents::memguard::{MemoryGuard, MemoryStatus};
use crate::hub::RoomInfo;
use std::path::Path;
#[cfg(unix)]
use std::sync::atomic::{AtomicU64, Ordering};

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
        codex: None,
        claude_mcp,
        timeout: Duration::from_secs(60),
    }
}

fn events(hub: &Hub, code: &str, part: &str) -> usize {
    hub.messages(code, 0)
        .unwrap()
        .iter()
        .filter(|m| m.kind == "event" && m.body.contains(part))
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

    hub.post_user(&room.code, "@Claude edit first").unwrap();
    wait_for("the first writer", || dir.path().join("first").exists()).await;
    hub.post_user(&room.code, "@Codex edit second").unwrap();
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

    hub.post_user(&room.code, "@Claude edit").unwrap();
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
        member_id: 7,
        result: FAILED,
        started: Instant::now(),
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
    hub.post_user(&room.code, "@Claude start").unwrap();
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
    let status = || hub.members(&room.code).unwrap()[0].status.clone();
    assert_eq!(
        status(),
        "working",
        "the next start reports the interruption"
    );
    assert_eq!(events(&hub, &room.code, "could not run"), 0);
    hub.reset_interrupted_turns().unwrap();
    assert_eq!(status(), "waiting");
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
        "stopped"
    );

    hub.post_user(&room.code, "@Claude try again").unwrap();
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(failed(), 4, "a new message starts at once");
    tokio::time::sleep(Duration::from_secs(3 * 3600)).await;
    assert_eq!((failed(), stopped()), (6, 2));
    ct.cancel();
}
