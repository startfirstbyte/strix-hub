//! The finish (time or success) must turn off the entire process tree, even if the
//! The command is opened through the `.cmd` shim and then the rest of the process is started.
#![cfg(windows)]
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::too_many_lines,
    clippy::disallowed_methods,
    reason = "a test may panic, lock directly and run one long scenario"
)]

use std::{
    path::Path,
    process::Stdio,
    time::{Duration, Instant},
};

use strix::proctree;

/// Run a turn with a `claude.cmd` with a `body` body, like the agent round does.
async fn run_turn(dir: &Path, body: &str, timeout: Duration) -> proctree::Finished {
    let program = dir.join("claude.cmd");
    std::fs::write(&program, format!("@echo off\r\n{body}")).unwrap();
    let mut cmd = tokio::process::Command::new(program);
    cmd.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let (child, tree) = proctree::spawn(&mut cmd).unwrap();
    proctree::wait(child, tree, Vec::new(), timeout)
        .await
        .unwrap()
}

#[tokio::test]
async fn timed_out_turn_kills_grandchildren() {
    let dir = tempfile::tempdir().unwrap();
    let started = dir.path().join("started");
    let survived = dir.path().join("survived");
    // The running `grandchild.cmd` waits about 10 seconds and writes a marker if still alive.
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

    assert!(done.output.is_none(), "The turn should time out");
    assert!(
        started.exists(),
        "The grandchild process should have started"
    );
    tokio::time::sleep(Duration::from_secs(8)).await;
    assert!(
        !survived.exists(),
        "The grandchild process survived turn cancellation"
    );
}

#[tokio::test]
async fn successful_turn_does_not_wait_for_a_grandchild_holding_the_pipe() {
    let dir = tempfile::tempdir().unwrap();
    let alive = dir.path().join("alive");
    // The process takes about two minutes, keeps the stdout of the turn (inheritance) and
    // keeps the `alive` file open so it hasn't been deleted while it's alive.
    std::fs::write(
        dir.path().join("grandchild.cmd"),
        "@echo off\r\nping -n 120 127.0.0.1 > \"%~dp0alive\"\r\n",
    )
    .unwrap();
    // Commander, wait for your progress. Run and get out.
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
    // Windows disables the non-sync process: try deleting it in a few seconds.
    let mut removed = std::fs::remove_file(&alive);
    for _ in 0..100 {
        if removed.is_ok() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
        removed = std::fs::remove_file(&alive);
    }
    removed.expect("The grandchild process survived turn completion");
}
