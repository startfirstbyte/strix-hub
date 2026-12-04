//! Agent do Strix tự mở, chạy bằng lệnh `claude` và `gemini` giả.
#![cfg(unix)]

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

async fn wait_for(mut f: impl FnMut() -> bool) {
    for _ in 0..100 {
        if f() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("hết thời gian chờ");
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
    let glog = dir.path().join("glog");
    let gemini = fake(
        dir.path(),
        "gemini",
        &format!(
            "echo \"$@\" >> {0}; echo \"defaults=$GEMINI_CLI_SYSTEM_DEFAULTS_PATH\" >> {0}; cat > /dev/null; echo '{{\"type\":\"init\",\"session_id\":\"g-123\"}}'; echo '{{\"type\":\"result\",\"status\":\"success\"}}'",
            glog.display()
        ),
    );
    let hub = Arc::new(Hub::new(
        db::open_in_memory().unwrap(),
        "http://127.0.0.1:7777",
    ));
    let room = hub
        .create_room(
            "",
            "tách payments",
            Some(proj.path().to_str().unwrap()),
            "review",
        )
        .unwrap();
    let coder = hub
        .launch_agent(
            &room.code,
            Provider::Claude,
            "Coder",
            Some("sonnet"),
            Some("high"),
        )
        .unwrap();
    let designer = hub
        .launch_agent(
            &room.code,
            Provider::Gemini,
            "Designer",
            Some("pro"),
            Some("low"),
        )
        .unwrap();
    assert!(
        hub.launch_agent(&room.code, Provider::Gemini, "Designer", None, Some("max"))
            .is_err()
    );

    let ct = CancellationToken::new();
    tokio::spawn(agent_loop(
        hub.clone(),
        AgentEngine {
            claude: Some(claude),
            gemini: Some(gemini),
            claude_mcp: dir.path().join("mcp.json"),
            gemini_defaults: dir.path().join("gemini.json"),
            timeout: Duration::from_secs(30),
        },
        ct.clone(),
    ));

    // Chưa có tin thì không chạy.
    tokio::time::sleep(Duration::from_millis(2500)).await;
    assert!(!log.exists());

    hub.post_user(&room.code, "@Coder @Designer bắt đầu")
        .unwrap();
    wait_for(|| log.exists() && glog.exists()).await;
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
    assert!(seen.contains("Bạn là Coder"), "{seen}");

    let gseen = std::fs::read_to_string(&glog).unwrap();
    assert!(
        gseen.contains("--approval-mode auto_edit --allowed-mcp-server-names strix"),
        "{gseen}"
    );
    assert!(gseen.contains("-m pro"), "{gseen}");
    assert!(gseen.contains("defaults="), "{gseen}");

    // Lượt xong: về chờ, Gemini nhớ id phiên, không chạy lại khi không có tin mới.
    wait_for(|| {
        let ms = hub.members(&room.code).unwrap();
        ms.iter()
            .filter(|m| m.launched)
            .all(|m| m.status == "waiting")
    })
    .await;
    let job = hub.agent_job(designer).unwrap().unwrap();
    assert_eq!(job.session.as_deref(), Some("g-123"));
    std::fs::remove_file(&log).unwrap();
    tokio::time::sleep(Duration::from_millis(2500)).await;
    assert!(!log.exists(), "không có tin mới thì không chạy lại");

    // Lượt sau của Gemini nối lại phiên.
    hub.post_user(&room.code, "@Designer thêm màn Success")
        .unwrap();
    wait_for(|| {
        std::fs::read_to_string(&glog)
            .unwrap()
            .contains("--resume g-123")
    })
    .await;

    // Xoá agent: không chạy nữa.
    hub.remove_member(coder).unwrap();
    hub.post_user(&room.code, "@Coder còn đó không").unwrap();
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
    let hub = Arc::new(Hub::new(
        db::open_in_memory().unwrap(),
        "http://127.0.0.1:7777",
    ));
    let room = hub
        .create_room("", "việc", Some(proj.path().to_str().unwrap()), "auto")
        .unwrap();
    hub.launch_agent(&room.code, Provider::Claude, "Coder", None, None)
        .unwrap();
    let ct = CancellationToken::new();
    tokio::spawn(agent_loop(
        hub.clone(),
        AgentEngine {
            claude: Some(claude),
            gemini: None,
            claude_mcp: dir.path().join("mcp.json"),
            gemini_defaults: dir.path().join("gemini.json"),
            timeout: Duration::from_secs(30),
        },
        ct.clone(),
    ));
    hub.post_user(&room.code, "@Coder làm đi").unwrap();
    wait_for(|| {
        hub.messages(&room.code, 0)
            .unwrap()
            .iter()
            .any(|m| m.body.starts_with("Coder 1") || m.body.contains("chưa chạy được"))
    })
    .await;
    let msgs = hub.messages(&room.code, 0).unwrap();
    let err = msgs
        .iter()
        .find(|m| m.body.contains("chưa chạy được"))
        .unwrap();
    assert!(err.body.contains("/login"), "{}", err.body);
    tokio::time::sleep(Duration::from_millis(3000)).await;
    assert_eq!(
        std::fs::read_to_string(&count).unwrap().lines().count(),
        1,
        "chờ trước khi thử lại"
    );
    ct.cancel();
}

#[tokio::test]
async fn gemini_agents_run_through_agy() {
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
    let hub = Arc::new(Hub::new(
        db::open_in_memory().unwrap(),
        "http://127.0.0.1:7777",
    ));
    let room = hub
        .create_room(
            "",
            "màn checkout",
            Some(proj.path().to_str().unwrap()),
            "review",
        )
        .unwrap();
    let id = hub
        .launch_agent(
            &room.code,
            Provider::Gemini,
            "Designer",
            Some("gemini-3.5-pro"),
            Some("medium"),
        )
        .unwrap();
    let ct = CancellationToken::new();
    tokio::spawn(agent_loop(
        hub.clone(),
        AgentEngine {
            claude: None,
            gemini: Some(agy),
            claude_mcp: dir.path().join("mcp.json"),
            gemini_defaults: dir.path().join("gemini.json"),
            timeout: Duration::from_secs(30),
        },
        ct.clone(),
    ));
    hub.post_user(&room.code, "@Designer vẽ màn thanh toán")
        .unwrap();
    wait_for(|| hub.agent_job(id).unwrap().unwrap().session.as_deref() == Some("conv-7")).await;
    let seen = std::fs::read_to_string(&log).unwrap();
    for want in [
        "--output-format\njson",
        "--mode\naccept-edits",
        "--model\ngemini-3.5-pro",
        "--effort\nmedium",
        "Bạn là Designer",
    ] {
        assert!(seen.contains(want), "thiếu {want:?} trong {seen}");
    }
    hub.post_user(&room.code, "@Designer thêm màn Success")
        .unwrap();
    wait_for(|| {
        std::fs::read_to_string(&log)
            .unwrap()
            .contains("--conversation\nconv-7")
    })
    .await;
    ct.cancel();
}
