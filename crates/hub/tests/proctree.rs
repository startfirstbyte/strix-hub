//! Lượt kết thúc (quá giờ hay thành công) phải tắt cả cây tiến trình, kể cả khi
//! lệnh được mở qua shim `.cmd` rồi mở tiếp tiến trình khác.
#![cfg(windows)]

use std::{
    path::Path,
    process::Stdio,
    time::{Duration, Instant},
};

use strix::proctree;

/// Chạy một lượt bằng `claude.cmd` có thân `body`, như vòng agent làm.
async fn run_turn(dir: &Path, body: &str, timeout: Duration) -> proctree::Finished {
    let program = dir.join("claude.cmd");
    std::fs::write(&program, format!("@echo off\r\n{body}")).unwrap();
    let mut cmd = tokio::process::Command::new(program);
    cmd.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let (child, tree) = proctree::spawn(&mut cmd).unwrap();
    proctree::wait(child, tree, Vec::new(), timeout).await.unwrap()
}

#[tokio::test]
async fn timed_out_turn_kills_grandchildren() {
    let dir = tempfile::tempdir().unwrap();
    let started = dir.path().join("started");
    let survived = dir.path().join("survived");
    // `grandchild.cmd` báo đã chạy, chờ khoảng 10 giây rồi ghi dấu nếu còn sống.
    std::fs::write(
        dir.path().join("grandchild.cmd"),
        "@echo off\r\necho x> \"%~dp0started\"\r\nping -n 11 127.0.0.1 >nul\r\necho x> \"%~dp0survived\"\r\n",
    )
    .unwrap();
    let done = run_turn(
        dir.path(),
        "cmd /c \"%~dp0grandchild.cmd\"\r\n",
        Duration::from_secs(6),
    )
    .await;

    assert!(done.output.is_none(), "lượt phải quá giờ");
    assert!(started.exists(), "tiến trình cháu phải đã chạy");
    tokio::time::sleep(Duration::from_secs(8)).await;
    assert!(
        !survived.exists(),
        "tiến trình cháu vẫn sống sau khi dừng lượt"
    );
}

#[tokio::test]
async fn successful_turn_does_not_wait_for_a_grandchild_holding_the_pipe() {
    let dir = tempfile::tempdir().unwrap();
    let alive = dir.path().join("alive");
    // Tiến trình cháu sống khoảng 2 phút, giữ stdout của lượt (kế thừa) và giữ file
    // `alive` đang mở nên chưa xoá được file khi nó còn sống.
    std::fs::write(
        dir.path().join("grandchild.cmd"),
        "@echo off\r\nping -n 120 127.0.0.1 > \"%~dp0alive\"\r\n",
    )
    .unwrap();
    // Lệnh chính chờ tiến trình cháu chạy rồi thoát thành công.
    let begun = Instant::now();
    let done = run_turn(
        dir.path(),
        "start \"\" /b cmd /c \"%~dp0grandchild.cmd\"\r\n:cho\r\nif not exist \"%~dp0alive\" goto cho\r\necho {\"is_error\":false}\r\n",
        Duration::from_secs(60),
    )
    .await;
    assert!(done.output.is_some_and(|o| o.status.success()));
    assert!(
        begun.elapsed() < Duration::from_secs(30),
        "{:?}",
        begun.elapsed()
    );
    // Windows tắt tiến trình không đồng bộ: thử xoá trong vài giây.
    let mut removed = std::fs::remove_file(&alive);
    for _ in 0..100 {
        if removed.is_ok() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
        removed = std::fs::remove_file(&alive);
    }
    removed.expect("tiến trình cháu vẫn sống sau khi lượt xong");
}
