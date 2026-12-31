//! Room worktrees against real Git repositories.

use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};

use rusqlite::params;
use tokio_util::sync::CancellationToken;

use crate::agents::{RunningTurns, admit_agent_turn};
use crate::hub::{Hub, NewRoomProvider, RoomInfo};

/// A repository `shop` with one commit holding `base.txt` and `app/main.txt`.
struct Repo {
    hub: Arc<Hub>,
    dir: tempfile::TempDir,
}

impl Repo {
    fn new() -> Self {
        let repo = Self::without_a_commit();
        write(&repo.path(), "base.txt", "committed");
        write(&repo.path(), "app/main.txt", "app");
        repo.git(&["add", "."]);
        repo.git(&["commit", "-qm", "base"]);
        repo
    }

    fn without_a_commit() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let repo = Self {
            hub: Arc::new(Hub::new(crate::db::open_in_memory().unwrap())),
            dir,
        };
        std::fs::create_dir_all(repo.path()).unwrap();
        repo.git(&["init", "-q"]);
        // The machine's own settings must not change what the test sees.
        for (key, value) in [
            ("user.name", "Test"),
            ("user.email", "test@example.invalid"),
            ("commit.gpgsign", "false"),
            ("core.autocrlf", "false"),
            ("core.hooksPath", ".git/hooks"),
        ] {
            repo.git(&["config", key, value]);
        }
        repo
    }

    fn path(&self) -> PathBuf {
        // Git reports resolved paths, and a temporary folder may sit behind a link or short name.
        let root = dunce(&std::fs::canonicalize(self.dir.path()).unwrap());
        root.join("shop")
    }

    fn worktrees(&self) -> PathBuf {
        self.path().with_file_name("shop.worktrees")
    }

    fn git(&self, args: &[&str]) -> String {
        let mut cmd = std::process::Command::new("git");
        cmd.args(args).current_dir(self.path());
        for name in super::GIT_LOCATION_ENV {
            cmd.env_remove(name);
        }
        let out = cmd.output().unwrap();
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    /// Run `script` after every checkout, so also at the end of `git worktree add`.
    fn hook(&self, script: &str) {
        let path = ".git/hooks/post-checkout";
        write(&self.path(), path, &format!("#!/bin/sh\n{script}\n"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::Permissions::from_mode(0o755);
            std::fs::set_permissions(self.path().join(path), mode).unwrap();
        }
    }

    fn team(&self) -> Vec<NewRoomProvider> {
        let code = self
            .hub
            .list_labels()
            .unwrap()
            .into_iter()
            .find(|label| label.name == "Code")
            .unwrap()
            .id;
        vec![NewRoomProvider {
            provider: "claude".into(),
            master: false,
            label_ids: vec![code],
            model: None,
            effort: None,
        }]
    }

    async fn create(&self, folder: &Path) -> anyhow::Result<RoomInfo> {
        self.hub
            .create_worktree_room(folder.to_str().unwrap(), &self.team())
            .await
    }

    fn rooms(&self) -> usize {
        self.hub.list_rooms().unwrap().len()
    }

    fn assert_nothing_left(&self) {
        assert_eq!(self.rooms(), 0);
        assert!(!self.worktrees().exists(), "the worktree folder stayed");
        assert_eq!(self.git(&["branch", "--list", "strix/*"]), "");
        assert_eq!(self.git(&["worktree", "list"]).lines().count(), 1);
    }

    fn member(&self, room: &str) -> i64 {
        self.hub
            .conn()
            .query_row(
                "SELECT m.id FROM members m JOIN rooms r ON r.id = m.room_id WHERE r.code = ?1",
                [room],
                |r| r.get(0),
            )
            .unwrap()
    }
}

/// Drop the `\\?\` prefix that Windows canonical paths carry; stored paths are plain.
fn dunce(path: &Path) -> PathBuf {
    match path.to_str().and_then(|text| text.strip_prefix(r"\\?\")) {
        Some(plain) => PathBuf::from(plain),
        None => path.to_path_buf(),
    }
}

fn write(folder: &Path, path: &str, content: &str) {
    let file = folder.join(path);
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(file, content).unwrap();
}

#[tokio::test]
async fn worktree_starts_from_head() {
    let repo = Repo::new();
    write(&repo.path(), "base.txt", "not committed");
    write(&repo.path(), "new.txt", "untracked");
    let head = repo.git(&["rev-parse", "HEAD"]);

    let room = repo.create(&repo.path()).await.unwrap();

    let work = repo.worktrees().join(&room.code);
    assert_eq!(room.work_folder.as_deref(), work.to_str());
    assert_eq!(room.folder.as_deref(), repo.path().to_str());
    assert_eq!(
        std::fs::read_to_string(work.join("base.txt")).unwrap(),
        "committed"
    );
    assert!(!work.join("new.txt").exists());
    let branch = format!("strix/room-{}", room.code);
    assert_eq!(repo.git(&["rev-parse", &branch]), head);
    let stored: (String, String, String) = repo
        .hub
        .conn()
        .query_row(
            "SELECT r.worktree, r.worktree_start, m.folder FROM rooms r
             JOIN members m ON m.room_id = r.id WHERE r.code = ?1",
            [&room.code],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap();
    let work = work.to_str().unwrap().to_string();
    assert_eq!(stored, (work.clone(), head, work));
    let job = repo
        .hub
        .agent_job(repo.member(&room.code))
        .unwrap()
        .unwrap();
    assert_eq!(job.protected_folder, Some(repo.path()));
}

#[tokio::test]
async fn a_subfolder_project_works_in_the_same_subfolder_of_the_worktree() {
    let repo = Repo::new();

    let room = repo.create(&repo.path().join("app")).await.unwrap();

    let work = repo.worktrees().join(&room.code).join("app");
    assert_eq!(room.work_folder.as_deref(), work.to_str());
    assert!(work.join("main.txt").is_file());
}

#[tokio::test]
async fn new_room_can_offer_a_worktree_only_with_a_commit() {
    let repo = Repo::new();
    let offered = |folder: PathBuf| {
        let hub = repo.hub.clone();
        async move { hub.folder_worktree(folder.to_str().unwrap()).await.unwrap() }
    };
    assert!(offered(repo.path()).await.available);
    assert!(offered(repo.path().join("app")).await.available);
    assert!(!offered(repo.path().join("missing")).await.available);
    let empty = Repo::without_a_commit();
    assert!(!offered(empty.path()).await.available);
}

#[tokio::test]
async fn worktree_needs_git() {
    let repo = Repo::new();
    let plain = tempfile::tempdir().unwrap();

    let error = repo.create(plain.path()).await.unwrap_err().to_string();

    assert_eq!(error, "A worktree needs a Git repository");
    assert_eq!(repo.rooms(), 0);
}

#[tokio::test]
async fn worktree_needs_a_commit() {
    let repo = Repo::without_a_commit();

    let error = repo.create(&repo.path()).await.unwrap_err().to_string();

    assert_eq!(error, "Commit once before creating a worktree");
    assert_eq!(repo.rooms(), 0);
}

#[tokio::test]
async fn worktree_needs_a_committed_subfolder() {
    let repo = Repo::new();
    write(&repo.path(), "draft/a.txt", "a");

    let error = repo.create(&repo.path().join("draft")).await.unwrap_err();

    assert_eq!(error.to_string(), "This folder is not in the last commit");
    repo.assert_nothing_left();
}

#[tokio::test]
async fn worktree_skips_a_taken_name() {
    let repo = Repo::new();
    repo.git(&["branch", "strix/room-aaaa"]);
    write(&repo.worktrees(), "bbbb/keep.txt", "keep");
    let mut codes = ["aaaa", "bbbb", "cccc"].into_iter();

    let room = repo
        .hub
        .create_worktree_room_with(
            repo.path().to_str().unwrap(),
            &repo.team(),
            super::ADD_LIMIT,
            move || codes.next().unwrap().to_string(),
        )
        .await
        .unwrap();

    assert_eq!(room.code, "cccc");
    assert!(repo.worktrees().join("bbbb/keep.txt").is_file());
}

#[tokio::test]
async fn failed_checkout_hook_leaves_nothing() {
    let repo = Repo::new();
    repo.hook("echo the hook says no >&2\nexit 1");

    let error = repo.create(&repo.path()).await.unwrap_err().to_string();

    assert!(error.contains("the hook says no"), "{error}");
    repo.assert_nothing_left();
}

#[tokio::test]
async fn timed_out_worktree_add_leaves_nothing() {
    let repo = Repo::new();
    repo.hook("sleep 60");
    let started = Instant::now();

    let error = repo
        .hub
        .create_worktree_room_with(
            repo.path().to_str().unwrap(),
            &repo.team(),
            Duration::from_secs(5),
            || "slow".to_string(),
        )
        .await
        .unwrap_err()
        .to_string();

    assert!(error.contains("did not finish"), "{error}");
    assert!(
        started.elapsed() < Duration::from_secs(40),
        "{:?}",
        started.elapsed()
    );
    repo.assert_nothing_left();
}

#[tokio::test]
async fn failed_insert_removes_the_worktree() {
    let repo = Repo::new();
    repo.hub
        .conn()
        .execute_batch(
            "CREATE TRIGGER no_rooms BEFORE INSERT ON rooms
             BEGIN SELECT RAISE(ABORT, 'no rooms today'); END",
        )
        .unwrap();

    let error = repo.create(&repo.path()).await.unwrap_err();

    assert!(format!("{error:#}").contains("no rooms today"), "{error:#}");
    repo.assert_nothing_left();
}

#[tokio::test]
async fn project_change_during_creation_rejects_the_room() {
    let repo = Repo::new();
    repo.hub
        .create_labels_room(repo.path().to_str().unwrap(), &repo.team())
        .unwrap();
    repo.hook("sleep 3");
    let (hub, folder, team) = (repo.hub.clone(), repo.path(), repo.team());
    let creation = tokio::spawn(async move {
        hub.create_worktree_room_with(folder.to_str().unwrap(), &team, super::ADD_LIMIT, || {
            "move".to_string()
        })
        .await
    });
    while !repo.worktrees().join("move/base.txt").exists() {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    repo.hub
        .conn()
        .execute("UPDATE projects SET folder = ?1", params!["elsewhere"])
        .unwrap();

    let error = creation.await.unwrap().unwrap_err().to_string();

    assert!(error.contains("The project changed"), "{error}");
    assert_eq!(repo.rooms(), 1);
    assert!(!repo.worktrees().exists());
    assert_eq!(repo.git(&["branch", "--list", "strix/*"]), "");
}

#[tokio::test]
async fn worktree_room_writes_beside_the_project_room() {
    let repo = Repo::new();
    let project = repo
        .hub
        .create_labels_room(repo.path().to_str().unwrap(), &repo.team())
        .unwrap();
    let worktree = repo.create(&repo.path()).await.unwrap();
    // A second room that opens the worktree's path shares its working tree.
    let visitor = repo
        .hub
        .create_labels_room(worktree.work_folder.as_deref().unwrap(), &repo.team())
        .unwrap();
    let mut running = RunningTurns::new();
    let mut admit = |room: &str| {
        repo.hub.post_user_to_write(room, "edit").unwrap();
        admit_agent_turn(
            &repo.hub,
            &mut running,
            repo.member(room),
            &CancellationToken::new(),
        )
        .unwrap()
        .is_some()
    };

    assert!(admit(&project.code));
    assert!(admit(&worktree.code), "a worktree is its own working tree");
    assert!(!admit(&visitor.code), "one writer per working tree");
}

#[tokio::test]
async fn an_unknown_label_makes_no_worktree() {
    let repo = Repo::new();
    let mut team = repo.team();
    team[0].label_ids = vec![999];

    let error = repo
        .hub
        .create_worktree_room(repo.path().to_str().unwrap(), &team)
        .await
        .unwrap_err();

    assert!(error.to_string().contains("does not exist"), "{error}");
    repo.assert_nothing_left();
}

/// A new worktree room, and its work folder.
async fn created(repo: &Repo) -> (RoomInfo, PathBuf) {
    let room = repo.create(&repo.path()).await.unwrap();
    let work = repo.worktrees().join(&room.code);
    (room, work)
}

fn assert_kept(repo: &Repo, room: &RoomInfo, work: &Path) {
    assert!(work.join("base.txt").exists(), "the worktree was removed");
    let branch = format!("strix/room-{}", room.code);
    assert_ne!(repo.git(&["branch", "--list", &branch]), "");
}

fn assert_removed(repo: &Repo, work: &Path) {
    assert!(!work.exists(), "the worktree stayed");
    assert_eq!(repo.git(&["branch", "--list", "strix/*"]), "");
    assert_eq!(repo.git(&["worktree", "list"]).lines().count(), 1);
}

#[tokio::test]
async fn deleting_an_untouched_room_removes_its_worktree() {
    let repo = Repo::new();
    let (room, work) = created(&repo).await;

    repo.hub.delete_room(&room.code).await.unwrap();

    assert_removed(&repo, &work);
}

#[tokio::test]
async fn deleting_a_used_room_keeps_its_worktree() {
    let repo = Repo::new();
    repo.git(&["config", "core.excludesFile", ".git/no-such-file"]);
    write(&repo.path(), ".git/info/exclude", "*.log\n");
    let (spoken, spoken_work) = created(&repo).await;
    repo.hub.post_user(&spoken.code, "hello").unwrap();
    let mut kept = vec![(spoken, spoken_work)];
    for (path, content) in [
        ("base.txt", "changed"),
        ("new.txt", "untracked"),
        ("build.log", "ignored"),
    ] {
        let (room, work) = created(&repo).await;
        write(&work, path, content);
        kept.push((room, work));
    }

    for (room, work) in &kept {
        repo.hub.delete_room(&room.code).await.unwrap();
        assert_kept(&repo, room, work);
    }
    assert_eq!(repo.rooms(), 0);
}

#[tokio::test]
async fn deleting_a_room_keeps_a_worktree_with_commits() {
    let repo = Repo::new();
    let in_work = |work: &Path, args: &[&str]| {
        let mut all = vec!["-C", work.to_str().unwrap()];
        all.extend_from_slice(args);
        repo.git(&all);
    };
    let (committed, committed_work) = created(&repo).await;
    in_work(&committed_work, &["commit", "-qm", "more", "--allow-empty"]);
    let (detached, detached_work) = created(&repo).await;
    in_work(&detached_work, &["checkout", "-q", "--detach"]);

    for (room, work) in [(committed, committed_work), (detached, detached_work)] {
        repo.hub.delete_room(&room.code).await.unwrap();
        assert_kept(&repo, &room, &work);
    }
}

#[tokio::test]
async fn deleting_keeps_hidden_changes() {
    let repo = Repo::new();
    repo.git(&["config", "status.showUntrackedFiles", "no"]);
    let (untracked, untracked_work) = created(&repo).await;
    write(&untracked_work, "hidden.txt", "untracked");
    let mut kept = vec![(untracked, untracked_work)];
    for flag in ["--assume-unchanged", "--skip-worktree"] {
        let (room, work) = created(&repo).await;
        let folder = work.to_str().unwrap();
        repo.git(&["-C", folder, "update-index", flag, "base.txt"]);
        write(&work, "base.txt", "hidden edit");
        kept.push((room, work));
    }

    for (room, work) in &kept {
        repo.hub.delete_room(&room.code).await.unwrap();
        assert_kept(&repo, room, work);
    }
}

#[tokio::test]
async fn deleting_a_room_keeps_a_worktree_another_project_uses() {
    let repo = Repo::new();
    let (room, work) = created(&repo).await;
    let inside = work.join("app");
    let other = repo
        .hub
        .create_labels_room(inside.to_str().unwrap(), &repo.team())
        .unwrap();

    repo.hub.delete_room(&room.code).await.unwrap();

    assert_kept(&repo, &room, &work);
    assert_eq!(repo.rooms(), 1);
    repo.hub.delete_room(&other.code).await.unwrap();
}

#[tokio::test]
async fn discarding_a_room_with_uploads_removes_its_worktree() {
    let repo = Repo::new();
    let (room, work) = created(&repo).await;
    repo.hub
        .upload_user_file(&room.code, "note.txt", None, b"note")
        .unwrap();
    assert!(work.join(".strix/.gitignore").exists());

    repo.hub.delete_room(&room.code).await.unwrap();

    assert_removed(&repo, &work);
}

#[tokio::test]
async fn failed_removal_does_not_fail_the_delete() {
    let repo = Repo::new();
    let (room, work) = created(&repo).await;
    repo.git(&["worktree", "lock", work.to_str().unwrap()]);

    repo.hub.delete_room(&room.code).await.unwrap();

    assert_eq!(repo.rooms(), 0);
    assert_kept(&repo, &room, &work);
}

#[tokio::test]
async fn deleting_a_project_keeps_used_worktrees() {
    let repo = Repo::new();
    let (used, used_work) = created(&repo).await;
    repo.hub.post_user(&used.code, "hello").unwrap();
    let (_, unused_work) = created(&repo).await;

    repo.hub
        .delete_project(used.project_id.unwrap())
        .await
        .unwrap();

    assert_kept(&repo, &used, &used_work);
    assert!(!unused_work.exists());
}

/// Two rooms of the project folder, the first with a write turn running.
struct Waiting {
    repo: Repo,
    writer: RoomInfo,
    waiter: RoomInfo,
    running: RunningTurns,
    cancel: CancellationToken,
}

impl Waiting {
    fn new() -> Self {
        let repo = Repo::new();
        let folder = repo.path();
        let folder = folder.to_str().unwrap();
        let room = || repo.hub.create_labels_room(folder, &repo.team()).unwrap();
        let (writer, waiter) = (room(), room());
        let mut waiting = Self {
            repo,
            writer,
            waiter,
            running: RunningTurns::default(),
            cancel: CancellationToken::new(),
        };
        let writer = waiting.writer.code.clone();
        assert!(waiting.send(&writer));
        waiting
    }

    /// Send a message to the room and report whether its turn started.
    fn send(&mut self, room: &str) -> bool {
        self.repo.hub.post_user_to_write(room, "edit").unwrap();
        let member = self.repo.member(room);
        admit_agent_turn(&self.repo.hub, &mut self.running, member, &self.cancel)
            .unwrap()
            .is_some()
    }

    fn blocked_room(&self, room: &str) -> Option<String> {
        let queued = self.repo.hub.queued_requests(room).unwrap();
        queued.into_iter().next().and_then(|q| q.blocked_room)
    }
}

#[tokio::test]
async fn a_waiting_message_names_the_other_room() {
    let mut waiting = Waiting::new();
    let waiter = waiting.waiter.code.clone();

    assert!(!waiting.send(&waiter));

    // The first message named the room.
    let name = waiting
        .repo
        .hub
        .room_info(&waiting.writer.code)
        .unwrap()
        .name;
    assert_eq!(waiting.blocked_room(&waiter), Some(name.clone()));
    let folder = waiting.repo.path();
    let found = waiting
        .repo
        .hub
        .folder_worktree(folder.to_str().unwrap())
        .await
        .unwrap();
    assert_eq!(found.busy_room, Some(name));
}

#[test]
fn a_wait_inside_one_room_offers_no_worktree() {
    let mut waiting = Waiting::new();
    let writer = waiting.writer.code.clone();
    let claude = waiting.repo.member(&writer);
    let cancel = waiting.cancel.clone();
    // A second member of the writing room waits for its own room's lock.
    let (second, _) = waiting
        .repo
        .hub
        .add_test_member(&writer, "claude_code")
        .unwrap();
    let request = waiting.repo.hub.post_user(&writer, "also edit").unwrap();
    waiting.repo.hub.record_write_requests(second, &[request]);
    {
        let conn = waiting.repo.hub.conn();
        conn.execute(
            "UPDATE members SET launched_by_hub = 1,
                    folder = (SELECT folder FROM members WHERE id = ?2) WHERE id = ?1",
            params![second, claude],
        )
        .unwrap();
        conn.execute(
            "INSERT OR REPLACE INTO inbox(member_id, message_id, wake)
             SELECT ?1, max(id), 1 FROM messages WHERE member_id IS NULL AND kind = 'chat'",
            [second],
        )
        .unwrap();
    }
    let started =
        admit_agent_turn(&waiting.repo.hub, &mut waiting.running, second, &cancel).unwrap();

    assert!(started.is_none());
    let queued = waiting.repo.hub.queued_requests(&writer).unwrap();
    let own = queued.iter().find(|q| q.member_id == second).unwrap();
    assert_eq!(
        (own.reason, own.blocked_room.as_deref()),
        (crate::agents::QueueReason::Busy, None)
    );
}

#[test]
fn only_a_writer_lock_wait_offers_a_worktree() {
    let mut waiting = Waiting::new();
    let waiter = waiting.waiter.code.clone();
    assert!(!waiting.send(&waiter));
    let member = waiting.repo.member(&waiter);
    waiting
        .repo
        .hub
        .conn()
        .execute(
            "UPDATE members SET quota_until = unixepoch() + 600 WHERE id = ?1",
            [member],
        )
        .unwrap();

    assert_eq!(waiting.blocked_room(&waiter), None);
}

#[test]
fn the_offer_follows_the_lock_holder() {
    let mut waiting = Waiting::new();
    let waiter = waiting.waiter.code.clone();
    assert!(!waiting.send(&waiter));
    let member = waiting.repo.member(&waiter);
    let room = waiting.waiter.id;
    // The other room's turn ends and a turn of the waiter's own room takes the lock.
    waiting.running.clear();
    waiting.running.insert(member + 1000, (room, true));

    assert!(!waiting.send(&waiter));

    assert_eq!(waiting.blocked_room(&waiter), None);
}

#[tokio::test]
async fn worktree_room_waits_for_a_free_slot() {
    let repo = Repo::new();
    let (room, _) = created(&repo).await;
    let member = repo.member(&room.code);
    repo.hub.post_user_to_write(&room.code, "edit").unwrap();
    // Three write turns of other rooms fill every slot.
    let mut running: RunningTurns = (1..=3).map(|n| (member + n, (room.id + n, true))).collect();
    let cancel = CancellationToken::new();

    let started = admit_agent_turn(&repo.hub, &mut running, member, &cancel).unwrap();
    assert!(started.is_none());

    running.clear();
    let started = admit_agent_turn(&repo.hub, &mut running, member, &cancel).unwrap();
    assert!(started.is_some());
}

#[tokio::test]
async fn worktree_room_belongs_to_the_project() {
    let repo = Repo::new();
    let folder = repo.path();
    let project_room = repo
        .hub
        .create_labels_room(folder.to_str().unwrap(), &repo.team())
        .unwrap();

    let (room, _) = created(&repo).await;

    // Saved permission rules and skill script trust are keyed on the project.
    assert_eq!(room.project_id, project_room.project_id);
}

#[tokio::test]
async fn handoff_stays_in_the_worktree() {
    let repo = Repo::new();
    let (room, work) = created(&repo).await;
    let master = repo.member(&room.code);
    let (next, _) = repo.hub.add_test_member(&room.code, "codex").unwrap();

    repo.hub.set_master(&room.code, next).unwrap();
    repo.hub.remove_member(master).unwrap();

    let info = repo.hub.room_info(&room.code).unwrap();
    assert_eq!(info.work_folder.as_deref(), work.to_str());
}

#[tokio::test]
async fn deleting_never_removes_a_committed_gitignore() {
    let repo = Repo::new();
    write(&repo.path(), ".strix/.gitignore", "files/\n");
    repo.git(&["add", "-f", ".strix/.gitignore"]);
    repo.git(&["commit", "-qm", "own ignore file"]);
    let (used, used_work) = created(&repo).await;
    write(&used_work, "new.txt", "untracked");
    let (untouched, untouched_work) = created(&repo).await;

    repo.hub.delete_room(&used.code).await.unwrap();
    repo.hub.delete_room(&untouched.code).await.unwrap();

    assert!(used_work.join(".strix/.gitignore").exists());
    assert!(!untouched_work.exists());
}

#[tokio::test]
async fn a_kept_worktree_keeps_the_gitignore_the_hub_wrote() {
    let repo = Repo::new();
    let (room, work) = created(&repo).await;
    repo.hub
        .upload_user_file(&room.code, "note.txt", None, b"note")
        .unwrap();
    write(&work, "new.txt", "untracked");

    repo.hub.delete_room(&room.code).await.unwrap();

    assert_kept(&repo, &room, &work);
    assert!(work.join(".strix/.gitignore").exists());
}
