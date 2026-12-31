//! A real turn through the agent's lap with a fake `claude` command: the final answer enters the room itself.
//! It runs on both Windows (shim `.cmd`) and Unix.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::too_many_lines,
    clippy::disallowed_methods,
    reason = "a test may panic, lock directly and run one long scenario"
)]

use std::{path::PathBuf, sync::Arc, time::Duration};
use strix::hub::MemberStatus;
use strix::hub::MessageKind;

use strix::{
    agents::{AgentEngine, Provider, agent_loop},
    db,
    hub::Hub,
};
use tokio_util::sync::CancellationToken;

/// `claude` fakes the JSON result of a successful turn.
fn fake_claude(dir: &std::path::Path, json: &str) -> PathBuf {
    std::fs::write(dir.join("result.json"), format!("{json}\n")).unwrap();
    #[cfg(windows)]
    {
        let path = dir.join("claude.cmd");
        std::fs::write(&path, "@echo off\r\ntype \"%~dp0result.json\"\r\n").unwrap();
        path
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let path = dir.join("claude");
        std::fs::write(
            &path,
            "#!/bin/sh\ncat > /dev/null\ncat \"${0%/*}/result.json\"\n",
        )
        .unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path
    }
}

#[tokio::test]
async fn successful_turn_posts_its_final_answer() {
    let dir = tempfile::tempdir().unwrap();
    let proj = tempfile::tempdir().unwrap();
    let answer = "ASK The project setting is active.

The project file takes precedence over the user default.

Where should the change apply?

| Option | Effect | Recommendation |
| --- | --- | --- |
| Project | Changes this workspace | Recommended for this request |
| User | Changes the default for all workspaces | |";
    let json = serde_json::json!({"is_error": false, "result": answer});
    let claude = fake_claude(dir.path(), &json.to_string());
    let mcp = dir.path().join("mcp.json");
    strix::runner::write_mcp_config(&mcp, 7777, "tok").unwrap();

    let database = dir.path().join("strix.db");
    let hub = Arc::new(Hub::new(db::open(&database).unwrap()));
    let room = hub
        .create_room("", "Work", Some(proj.path().to_str().unwrap()), "review")
        .unwrap();
    db::open(&database)
        .unwrap()
        .execute(
            "UPDATE rooms SET permission_mode = NULL WHERE id = ?1",
            [room.id],
        )
        .unwrap();
    hub.launch_test_agent(&room.code, Provider::Claude, &["Planning"])
        .unwrap();
    let ct = CancellationToken::new();
    tokio::spawn(agent_loop(
        hub.clone(),
        AgentEngine {
            claude: Some(claude),
            antigravity: None,
            codex: None,
            claude_mcp: mcp,
            timeout: Duration::from_secs(30),
        },
        ct.clone(),
    ));
    // A write turn: a read turn would first check the sign-in of a real Claude Code.
    hub.post_user_to_write(
        &room.code,
        "Check which setting applies and ask where to change it.",
    )
    .unwrap();

    let replies = || {
        hub.messages(&room.code, 0)
            .unwrap()
            .into_iter()
            .filter(|m| m.kind == MessageKind::Chat && m.from_agent)
            .map(|m| m.body)
            .collect::<Vec<_>>()
    };
    for _ in 0..200 {
        if !replies().is_empty()
            && hub.members(&room.code).unwrap()[0].status == MemberStatus::Waiting
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(replies(), [answer]);
    // No messages, no running, no posting.
    tokio::time::sleep(Duration::from_millis(2500)).await;
    assert_eq!(replies().len(), 1);
    ct.cancel();
}
