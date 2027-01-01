use std::process::Stdio;

use super::*;

/// Builds a string in the shell itself, which takes far more than the 64 MB limit of the tests.
const HOG: &str = "x=x; while :; do x=$x$x; done";

fn sh(script: &str) -> Command {
    let mut cmd = Command::new("/bin/sh");
    cmd.args(["-c", script])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    cmd
}

/// CI containers may have no systemd user manager. The process then runs without a scope.
fn skipped(scope: Option<&Scope>) -> bool {
    if scope.is_none() {
        eprintln!("skipped: no systemd user manager with a memory controller");
    }
    scope.is_none()
}

#[test]
fn memory_events_tell_which_limit_was_reached() {
    let events = |oom, kills| format!("max 9\noom {oom}\noom_kill {kills}\noom_group_kill 7\n");
    assert_eq!(memory_kill(&events(1, 1)), Some(MemoryKill::Tree));
    assert_eq!(memory_kill(&events(0, 1)), Some(MemoryKill::Shared));
    assert_eq!(memory_kill(&events(1, 0)), None);
    assert_eq!(memory_kill("max 9\n"), None);
}

#[test]
fn the_shared_limit_leaves_memory_for_the_rest_of_the_machine() {
    let physical = physical_memory().unwrap();
    let shared = Limits::new(64).shared_bytes.unwrap();
    assert!(shared > physical / 2 && shared < physical / 5 * 4);
}

/// Removes the limit that a test set on a slice of its own.
struct TestSlice(String);

impl Drop for TestSlice {
    fn drop(&mut self) {
        for action in ["revert", "stop"] {
            let _ = std::process::Command::new("systemctl")
                .args(["--user", action, &self.0])
                .output();
        }
    }
}

/// Two trees stay below their own limits, and the larger one is stopped by the shared limit.
#[tokio::test]
async fn trees_share_one_limit() {
    let slice = TestSlice(format!("app-strix_test_{}.slice", std::process::id()));
    let limits = Limits {
        tree_mb: 512,
        slice: slice.0.clone(),
        shared_bytes: Some(64 * MB),
    };
    let (mut idle, idle_scope) = spawn(&mut sh("read -r _"), &limits).unwrap();
    let script = format!("sh -c '{HOG}'; echo \"tool exit $?\"; read -r _");
    let (mut busy, busy_scope) = spawn(&mut sh(&script), &limits).unwrap();
    if skipped(idle_scope.as_ref()) || skipped(busy_scope.as_ref()) {
        return;
    }
    let mut line = String::new();
    let mut stdout = tokio::io::BufReader::new(busy.stdout.take().unwrap());
    tokio::io::AsyncBufReadExt::read_line(&mut stdout, &mut line)
        .await
        .unwrap();
    assert_eq!(line, "tool exit 137\n");
    assert_eq!(busy_scope.unwrap().memory_kill(), Some(MemoryKill::Shared));
    assert_eq!(idle_scope.unwrap().memory_kill(), None);
    for child in [&mut idle, &mut busy] {
        drop(child.stdin.take());
        assert!(child.wait().await.unwrap().code().is_some());
    }
}

#[tokio::test]
async fn only_the_process_over_the_limit_is_killed() {
    let script = format!("sh -c '{HOG}'; echo \"tool exit $?\"; read -r _");
    let (mut child, scope) = spawn(&mut sh(&script), &Limits::new(64)).unwrap();
    if skipped(scope.as_ref()) {
        return;
    }
    let mut line = String::new();
    let mut stdout = tokio::io::BufReader::new(child.stdout.take().unwrap());
    tokio::io::AsyncBufReadExt::read_line(&mut stdout, &mut line)
        .await
        .unwrap();
    assert_eq!(line, "tool exit 137\n");
    assert_eq!(scope.unwrap().memory_kill(), Some(MemoryKill::Tree));
    drop(child.stdin.take());
    assert!(child.wait().await.unwrap().code().is_some());
}

#[tokio::test]
async fn the_process_starts_inside_its_scope() {
    let (child, scope) = spawn(&mut sh("cat /proc/self/cgroup"), &Limits::new(64)).unwrap();
    if skipped(scope.as_ref()) {
        return;
    }
    let pid = child.id().unwrap();
    let output = child.wait_with_output().await.unwrap();
    let cgroup = String::from_utf8(output.stdout).unwrap();
    assert!(
        cgroup.trim().ends_with(&format!("/strix-{pid}.scope")),
        "{cgroup}"
    );
}

#[tokio::test]
async fn a_missing_program_is_reported_without_waiting() {
    let begun = Instant::now();
    let error = spawn(
        &mut Command::new("/nonexistent/strix-test"),
        &Limits::new(64),
    )
    .err()
    .unwrap();
    assert_eq!(error.kind(), io::ErrorKind::NotFound);
    assert!(begun.elapsed() < Duration::from_secs(4));
}
