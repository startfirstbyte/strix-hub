//! Lượt thư ký bị dừng vì quá giờ phải tắt cả cây tiến trình, kể cả khi lệnh được mở
//! qua shim `.cmd` rồi mở tiếp tiến trình khác.
#![cfg(windows)]

use std::{sync::Arc, time::Duration};

use strix::{
    db,
    hub::Hub,
    runner::{EngineConfig, run_turn},
};

#[tokio::test]
async fn timed_out_turn_kills_grandchildren() {
    let dir = tempfile::tempdir().unwrap();
    let started = dir.path().join("started");
    let survived = dir.path().join("survived");
    // `grandchild.cmd` báo đã chạy, chờ khoảng 3 giây rồi ghi dấu nếu còn sống.
    std::fs::write(
        dir.path().join("grandchild.cmd"),
        "@echo off\r\necho x> \"%~dp0started\"\r\nping -n 4 127.0.0.1 >nul\r\necho x> \"%~dp0survived\"\r\n",
    )
    .unwrap();
    let program = dir.path().join("claude.cmd");
    std::fs::write(&program, "@echo off\r\ncmd /c \"%~dp0grandchild.cmd\"\r\n").unwrap();

    let hub = Arc::new(Hub::new(
        db::open_in_memory().unwrap(),
        "http://127.0.0.1:7777",
    ));
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    hub.enable_secretary(tx);
    let room = hub.create_room("", "việc thử", None, "review").unwrap();
    let mut cfg = EngineConfig::new(program, dir.path().join("mcp.json"));
    cfg.timeout = Duration::from_millis(1500);

    let err = run_turn(&hub, &cfg, room.id).await.unwrap_err();
    assert!(err.to_string().contains("quá"), "{err}");
    assert!(started.exists(), "tiến trình cháu phải đã chạy");
    tokio::time::sleep(Duration::from_secs(4)).await;
    assert!(
        !survived.exists(),
        "tiến trình cháu vẫn sống sau khi dừng lượt"
    );
}
