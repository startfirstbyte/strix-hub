//! The agent was opened by Strix itself, running `claude` and `agy` fake commands.
#![cfg(unix)]
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::too_many_lines,
    clippy::disallowed_methods,
    reason = "a test may panic, lock directly and run one long scenario"
)]

use std::{os::unix::fs::PermissionsExt, path::Path, sync::Arc, time::Duration};

use strix::{
    agents::{AgentEngine, Provider, agent_loop},
    db,
    hub::Hub,
};
use tokio_util::sync::CancellationToken;

fn fake(dir: &Path, name: &str, body: &str) -> std::path::PathBuf {
    let path = dir.join(name);
    std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    path
}

fn use_legacy_room_mode(database: &Path, room_id: i64) {
    db::open(database)
        .unwrap()
        .execute(
            "UPDATE rooms SET permission_mode = NULL WHERE id = ?1",
            [room_id],
        )
        .unwrap();
}

fn set_model_and_effort(database: &Path, member_id: i64, model: &str, effort: &str) {
    db::open(database)
        .unwrap()
        .execute(
            "UPDATE members SET model = ?2, effort = ?3 WHERE id = ?1",
            rusqlite::params![member_id, model, effort],
        )
        .unwrap();
}

async fn wait_for(mut f: impl FnMut() -> bool) {
    for _ in 0..100 {
        if f() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("Timed out");
}

#[tokio::test]
async fn launched_agents_run_when_woken() {
    let dir = tempfile::tempdir().unwrap();
    let proj = tempfile::tempdir().unwrap();
    let log = dir.path().join("log");
    let claude = fake(
        dir.path(),
        "claude",
        &format!(
            "pwd >> {0}; echo \"$@\" >> {0}; cat >> {0}; echo '{{\"is_error\":false,\"result\":\"ok\"}}'",
            log.display()
        ),
    );
    let alog = dir.path().join("alog");
    let agy = fake(
        dir.path(),
        "agy",
        &format!(
            "printf '%s\\n' \"$@\" >> {0}; echo '{{\"conversation_id\":\"g-123\",\"status\":\"SUCCESS\",\"response\":\"ok\"}}'",
            alog.display()
        ),
    );
    let database = dir.path().join("strix.db");
    let hub = Arc::new(Hub::new(
        db::open(&database).unwrap(),
        "http://127.0.0.1:7777",
    ));
    let room = hub
        .create_room(
            "",
            "split payments",
            Some(proj.path().to_str().unwrap()),
            "review",
        )
        .unwrap();
    use_legacy_room_mode(&database, room.id);
    let coder = hub
        .launch_test_agent(&room.code, Provider::Claude, &["Code"])
        .unwrap();
    let designer = hub
        .launch_test_agent(&room.code, Provider::Antigravity, &["Design"])
        .unwrap();
    set_model_and_effort(&database, coder, "sonnet", "high");
    set_model_and_effort(&database, designer, "pro", "low");
    // Each provider runs one agent per room.
    assert!(
        hub.launch_test_agent(&room.code, Provider::Antigravity, &["Design"])
            .is_err()
    );

    let ct = CancellationToken::new();
    tokio::spawn(agent_loop(
        hub.clone(),
        AgentEngine {
            claude: Some(claude),
            antigravity: Some(agy),
            codex: None,
            claude_mcp: claude_mcp(&dir),
            timeout: Duration::from_secs(30),
        },
        ct.clone(),
    ));

    // No messages, not running.
    tokio::time::sleep(Duration::from_millis(2500)).await;
    assert!(!log.exists());

    hub.post_user(&room.code, "@Claude @Antigravity begin")
        .unwrap();
    wait_for(|| log.exists() && alog.exists()).await;
    tokio::time::sleep(Duration::from_millis(500)).await;

    let seen = std::fs::read_to_string(&log).unwrap();
    assert!(
        seen.contains(&proj.path().canonicalize().unwrap().display().to_string()),
        "{seen}"
    );
    assert!(
        seen.contains("--model sonnet --effort high --session-id"),
        "{seen}"
    );
    assert!(
        seen.contains("--permission-mode acceptEdits --strict-mcp-config"),
        "{seen}"
    );
    assert!(
        seen.contains("You are Claude (Master) in Strix room"),
        "{seen}"
    );

    let aseen = std::fs::read_to_string(&alog).unwrap();
    for want in [
        "--output-format\nstream-json",
        "--mode\naccept-edits",
        "--print-timeout\n30s",
        "--model\npro",
        "--effort\nlow",
        "You are Antigravity in Strix room",
    ] {
        assert!(aseen.contains(want), "Missing {want:?} in {aseen}");
    }
    assert!(!aseen.contains("--dangerously-skip-permissions"), "{aseen}");

    // Pass: back to wait, Antigravity remembers the session id, doesn't run back when there's no messages.
    wait_for(|| {
        let ms = hub.members(&room.code).unwrap();
        ms.iter()
            .filter(|m| m.launched)
            .all(|m| m.status == "waiting")
    })
    .await;
    let job = hub.agent_job(designer).unwrap().unwrap();
    assert_eq!(job.session.as_deref(), Some("g-123"));
    // The final answer of each turn is self-posted into the room.
    let msgs = hub.messages(&room.code, 0).unwrap();
    let replies = msgs
        .iter()
        .filter(|m| m.kind == "chat" && m.from_agent && m.body == "ok")
        .count();
    assert_eq!(replies, 2, "Missing an agent's reply");
    std::fs::remove_file(&log).unwrap();
    tokio::time::sleep(Duration::from_millis(2500)).await;
    assert!(
        !log.exists(),
        "An agent must wait for a new message before running again"
    );

    // Antigravity's follow-up resumes the session.
    hub.post_user(&room.code, "@Antigravity add the success screen")
        .unwrap();
    wait_for(|| {
        std::fs::read_to_string(&alog)
            .unwrap()
            .contains("--conversation\ng-123")
    })
    .await;

    // Stop the run.
    hub.remove_member(coder).unwrap();
    hub.post_user(&room.code, "@Claude are you still there?")
        .unwrap();
    tokio::time::sleep(Duration::from_millis(2500)).await;
    assert!(!log.exists());
    ct.cancel();
}

#[tokio::test]
async fn failed_turn_reports_and_backs_off() {
    let dir = tempfile::tempdir().unwrap();
    let proj = tempfile::tempdir().unwrap();
    let count = dir.path().join("count");
    let claude = fake(
        dir.path(),
        "claude",
        &format!(
            "echo x >> {}; cat > /dev/null; echo '{{\"is_error\":true,\"result\":\"Failed to authenticate: OAuth session expired\"}}'; exit 1",
            count.display()
        ),
    );
    let database = dir.path().join("strix.db");
    let hub = Arc::new(Hub::new(
        db::open(&database).unwrap(),
        "http://127.0.0.1:7777",
    ));
    let room = hub
        .create_room("", "Work", Some(proj.path().to_str().unwrap()), "auto")
        .unwrap();
    use_legacy_room_mode(&database, room.id);
    hub.launch_test_agent(&room.code, Provider::Claude, &["Code"])
        .unwrap();
    let ct = CancellationToken::new();
    tokio::spawn(agent_loop(
        hub.clone(),
        AgentEngine {
            claude: Some(claude),
            antigravity: None,
            codex: None,
            claude_mcp: claude_mcp(&dir),
            timeout: Duration::from_secs(30),
        },
        ct.clone(),
    ));
    hub.post_user(&room.code, "@Claude start").unwrap();
    wait_for(|| {
        hub.messages(&room.code, 0)
            .unwrap()
            .iter()
            .any(|m| m.body.starts_with("Claude 1") || m.body.contains("could not run"))
    })
    .await;
    let msgs = hub.messages(&room.code, 0).unwrap();
    let err = msgs
        .iter()
        .find(|m| m.body.contains("could not run"))
        .unwrap();
    assert!(err.body.contains("Sign in"), "{}", err.body);
    // Failure to post anything to replace an agent.
    assert!(!msgs.iter().any(|m| m.kind == "chat" && m.from_agent));
    tokio::time::sleep(Duration::from_millis(3000)).await;
    assert_eq!(
        std::fs::read_to_string(&count).unwrap().lines().count(),
        1,
        "wait before retrying"
    );
    ct.cancel();
}

#[tokio::test]
async fn antigravity_agents_run_through_agy() {
    let dir = tempfile::tempdir().unwrap();
    let proj = tempfile::tempdir().unwrap();
    let log = dir.path().join("alog");
    let agy = fake(
        dir.path(),
        "agy",
        &format!(
            "printf '%s\\n' \"$@\" >> {0}; echo '{{\"conversation_id\":\"conv-7\",\"status\":\"SUCCESS\",\"response\":\"ok\"}}'",
            log.display()
        ),
    );
    let database = dir.path().join("strix.db");
    let hub = Arc::new(Hub::new(
        db::open(&database).unwrap(),
        "http://127.0.0.1:7777",
    ));
    let room = hub
        .create_room(
            "",
            "checkout screen",
            Some(proj.path().to_str().unwrap()),
            "auto",
        )
        .unwrap();
    let id = hub
        .launch_test_agent(&room.code, Provider::Antigravity, &["Design"])
        .unwrap();
    db::open(&database)
        .unwrap()
        .execute(
            "UPDATE members SET model = 'gemini-3.5-pro', effort = 'max' WHERE id = ?1",
            [id],
        )
        .unwrap();
    let ct = CancellationToken::new();
    tokio::spawn(agent_loop(
        hub.clone(),
        AgentEngine {
            claude: None,
            antigravity: Some(agy),
            codex: None,
            claude_mcp: dir.path().join("mcp.json"),
            timeout: Duration::from_secs(30),
        },
        ct.clone(),
    ));
    hub.post_user(&room.code, "@Antigravity design checkout")
        .unwrap();
    wait_for(|| hub.agent_job(id).unwrap().unwrap().session.as_deref() == Some("conv-7")).await;
    let seen = std::fs::read_to_string(&log).unwrap();
    for want in [
        "--output-format\nstream-json",
        "--mode\nauto",
        "--model\ngemini-3.5-pro",
        "--effort\nmax",
        "You are Antigravity (Master) in Strix room",
    ] {
        assert!(seen.contains(want), "Missing {want:?} in {seen}");
    }
    assert!(!seen.contains("--dangerously-skip-permissions"), "{seen}");
    hub.post_user(&room.code, "@Antigravity add the success screen")
        .unwrap();
    wait_for(|| {
        std::fs::read_to_string(&log)
            .unwrap()
            .contains("--conversation\nconv-7")
    })
    .await;
    ct.cancel();
}

/// General MCP configuration for agent Claude: each Hub turn reads it to record its own configuration.
fn claude_mcp(dir: &tempfile::TempDir) -> std::path::PathBuf {
    let path = dir.path().join("mcp.json");
    strix::runner::write_mcp_config(&path, 7777, "tok").unwrap();
    path
}
