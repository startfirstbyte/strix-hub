//! A dropped process tree must leave nothing of the turn behind on macOS and Linux.
#[cfg(target_os = "linux")]
use super::super::{ProcessGroup, ProcessTree, scope};
use super::super::{spawn, wait};
use std::{path::Path, process::Stdio, time::Duration};
use tokio::process::Command;

fn turn(dir: &Path, body: &str) -> Command {
    let mut command = Command::new("/bin/sh");
    command
        .args(["-c", body])
        .current_dir(dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    command
}

/// The PID a script saved, once the file is complete.
async fn saved_pid(path: &Path) -> i32 {
    for _ in 0..500 {
        if let Ok(text) = std::fs::read_to_string(path)
            && text.ends_with('\n')
        {
            return text.trim().parse().unwrap();
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("{} was not written", path.display());
}

async fn assert_ends(pid: i32) {
    for _ in 0..200 {
        // SAFETY: Signal 0 only checks whether the process exists.
        if unsafe { libc::kill(pid, 0) } != 0 {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    // SAFETY: The test started this process.
    unsafe { libc::kill(pid, libc::SIGKILL) };
    panic!("process {pid} outlived its turn");
}

#[tokio::test]
async fn dropping_the_tree_stops_background_processes() {
    let dir = tempfile::tempdir().unwrap();
    let mut command = turn(dir.path(), "sleep 60 & echo $! > pid; wait");
    let (_child, tree) = spawn(&mut command).unwrap();
    let pid = saved_pid(&dir.path().join("pid")).await;
    drop(tree);
    assert_ends(pid).await;
}

/// Claude Code runs each shell tool in its own process group.
#[tokio::test]
async fn dropping_the_tree_stops_descendants_in_their_own_group() {
    let dir = tempfile::tempdir().unwrap();
    let mut command = turn(
        dir.path(),
        "set -m; /bin/sh -c 'sleep 60 & echo $! > pid; wait' & wait",
    );
    let (_child, tree) = spawn(&mut command).unwrap();
    let pid = saved_pid(&dir.path().join("pid")).await;
    drop(tree);
    assert_ends(pid).await;
}

#[tokio::test]
async fn a_finished_turn_ends_leftovers_without_waiting_for_their_pipe() {
    let dir = tempfile::tempdir().unwrap();
    let mut command = turn(dir.path(), "sleep 60 & echo $! > pid; echo done");
    let (child, tree) = spawn(&mut command).unwrap();
    let finished = tokio::time::timeout(
        Duration::from_secs(10),
        wait(child, tree, Vec::new(), Duration::from_secs(60)),
    )
    .await
    .expect("the turn waited for a background process")
    .unwrap();
    assert_eq!(finished.output.unwrap().stdout, b"done\n");
    assert_ends(saved_pid(&dir.path().join("pid")).await).await;
}

/// A shell tool leads its own group, and what it leaves in the background stays there after the
/// shell exits.
#[tokio::test]
async fn dropping_the_tree_stops_orphans_in_another_group() {
    let dir = tempfile::tempdir().unwrap();
    // bash, because dash turns job control off without a terminal.
    let mut command = turn(
        dir.path(),
        r#"exec /bin/bash -c "set -m; /bin/sh -c 'sleep 60 & echo \$! > pid'; echo 1 > gone; sleep 60""#,
    );
    let (child, tree) = spawn(&mut command).unwrap();
    let pid = saved_pid(&dir.path().join("pid")).await;
    saved_pid(&dir.path().join("gone")).await;
    // SAFETY: Only reads the group of the process the test started.
    let group = unsafe { libc::getpgid(pid) };
    assert_ne!(
        group,
        child.id().unwrap() as i32,
        "the orphan left the group"
    );
    drop(tree);
    assert_ends(pid).await;
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_main_process_over_the_memory_limit_explains_its_end() {
    let mut cmd = Command::new("/bin/sh");
    cmd.args(["-c", "x=x; while :; do x=$x$x; done"])
        .kill_on_drop(true);
    let (child, scope) = scope::spawn(&mut cmd, &scope::Limits::new(64)).unwrap();
    if scope.is_none() {
        eprintln!("skipped: no systemd user manager with a memory controller");
        return;
    }
    let group = ProcessGroup::new(child.id().unwrap() as libc::pid_t);
    let tree = ProcessTree {
        _group: group,
        scope,
    };
    let done = wait(child, tree, Vec::new(), Duration::from_secs(60))
        .await
        .unwrap();
    assert!(!done.output.unwrap().status.success());
    assert!(done.memory_note.unwrap().contains("64 MB memory limit"));
}
