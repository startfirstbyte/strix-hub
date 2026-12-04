//! Bộ chạy thư ký với một lệnh `claude` giả: kiểm tra tham số, lời nhắc, và
//! cách báo lỗi khi lệnh hỏng.
#![cfg(unix)]

use std::{os::unix::fs::PermissionsExt, path::Path, sync::Arc, time::Duration};

use agenthub::{
    db,
    hub::{Hub, SecretaryCall},
    runner::{EngineConfig, run_loop, run_turn},
};
use tokio_util::sync::CancellationToken;

fn fake_claude(dir: &Path, body: &str) -> std::path::PathBuf {
    let path = dir.join("claude");
    std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    path
}

fn hub_with_secretary() -> (
    Arc<Hub>,
    tokio::sync::mpsc::UnboundedReceiver<SecretaryCall>,
) {
    let hub = Arc::new(Hub::new(
        db::open_in_memory().unwrap(),
        "http://127.0.0.1:7777",
    ));
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    hub.enable_secretary(tx);
    (hub, rx)
}

#[tokio::test]
async fn turn_runs_haiku_with_only_hub_tools() {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("log");
    let program = fake_claude(
        dir.path(),
        &format!("echo \"$@\" > {0}; cat >> {0}", log.display()),
    );
    let (hub, _rx) = hub_with_secretary();
    let room = hub
        .create_room("", "sửa lỗi tải video", None, "review")
        .unwrap();
    let cfg = EngineConfig::new(program, dir.path().join("mcp.json"));
    run_turn(&hub, &cfg, room.id).await.unwrap();
    let seen = std::fs::read_to_string(&log).unwrap();
    assert!(
        seen.contains("-p --model haiku --tools  --strict-mcp-config --mcp-config"),
        "{seen}"
    );
    assert!(seen.contains("mcp__agenthub__hub_digest"));
    assert!(!seen.contains("Bash"));
    let (_, key) = hub.secretary_job(room.id).unwrap().unwrap();
    assert!(
        seen.contains(&key),
        "lời nhắc phải có member_key của thư ký"
    );
}

#[tokio::test]
async fn failures_are_reported_once_in_the_room() {
    let dir = tempfile::tempdir().unwrap();
    let program = fake_claude(
        dir.path(),
        r#"echo '{"type":"result","is_error":true,"session_id":"'$$'","result":"Authentication error"}'; exit 1"#,
    );
    let (hub, rx) = hub_with_secretary();
    let room = hub.create_room("", "việc thử", None, "review").unwrap();
    let mut cfg = EngineConfig::new(program, dir.path().join("mcp.json"));
    cfg.debounce = Duration::from_millis(50);
    let ct = CancellationToken::new();
    tokio::spawn(run_loop(hub.clone(), cfg, rx, ct.clone()));
    hub.ask(&room.code, "tóm tắt giúp mình").unwrap();
    tokio::time::sleep(Duration::from_millis(400)).await;
    // câu hỏi mới khi đang chờ thử lại: không chạy lại ngay, không báo lỗi lần nữa
    hub.ask(&room.code, "câu thứ hai").unwrap();
    tokio::time::sleep(Duration::from_millis(600)).await;
    ct.cancel();
    let errors: Vec<_> = hub
        .messages(&room.code, 0)
        .unwrap()
        .into_iter()
        .filter(|m| m.body.starts_with("Thư ký chưa chạy được"))
        .collect();
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert_eq!(
        errors[0].body,
        "Thư ký chưa chạy được: Authentication error"
    );
}
