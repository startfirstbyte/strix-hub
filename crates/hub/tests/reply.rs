//! A real turn through the agent's lap with a fake `claude` command: the final answer enters the room itself.
//! It runs on both Windows (shim `.cmd`) and Unix.

use std::{path::PathBuf, sync::Arc, time::Duration};

use strix::{
    agents::{AgentEngine, Provider, agent_loop},
    db,
    hub::Hub,
};
use tokio_util::sync::CancellationToken;

/// `claude` fakes the JSON result of a successful turn.
fn fake_claude(dir: &std::path::Path, json: &str) -> PathBuf {
    #[cfg(windows)]
    {
        let path = dir.join("claude.cmd");
        std::fs::write(&path, format!("@echo off\r\necho {json}\r\n")).unwrap();
        path
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let path = dir.join("claude");
        std::fs::write(&path, format!("#!/bin/sh\ncat > /dev/null\necho '{json}'\n")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path
    }
}

#[tokio::test]
async fn successful_turn_posts_its_final_answer() {
    let dir = tempfile::tempdir().unwrap();
    let proj = tempfile::tempdir().unwrap();
    let claude = fake_claude(dir.path(), r#"{"is_error":false,"result":"Chao sep"}"#);
    let mcp = dir.path().join("mcp.json");
    strix::runner::write_mcp_config(&mcp, 7777, "tok").unwrap();

    let hub = Arc::new(Hub::new(
        db::open_in_memory().unwrap(),
        "http://127.0.0.1:7777",
    ));
    let room = hub
        .create_room("", "việc", Some(proj.path().to_str().unwrap()), "review")
        .unwrap();
    hub.launch_agent(&room.code, Provider::Claude, "Master", None, None)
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
    hub.post_user(&room.code, "chào").unwrap();

    let replies = || {
        hub.messages(&room.code, 0)
            .unwrap()
            .into_iter()
            .filter(|m| m.kind == "chat" && m.role.as_deref() == Some("Master"))
            .map(|m| m.body)
            .collect::<Vec<_>>()
    };
    for _ in 0..200 {
        if !replies().is_empty() && hub.members(&room.code).unwrap()[0].status == "waiting" {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(replies(), ["Chao sep"]);
    // No messages, no running, no posting.
    tokio::time::sleep(Duration::from_millis(2500)).await;
    assert_eq!(replies().len(), 1);
    ct.cancel();
}
