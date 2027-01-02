//! A room with a work folder of its own keeps every file and Git read inside it.

use std::{path::Path, sync::Arc};

use rusqlite::params;
use serde_json::{Value, json};

use crate::agents::Provider;
use crate::hub::{Hub, ProjectChange};
use crate::watch::{self, Tools};

/// A room of a project whose work folder is another directory. Nothing creates a worktree yet,
/// so the column is set here.
struct WorktreeRoom {
    hub: Arc<Hub>,
    project: tempfile::TempDir,
    work: tempfile::TempDir,
    code: String,
}

impl WorktreeRoom {
    fn new() -> Self {
        let project = tempfile::tempdir().unwrap();
        let work = tempfile::tempdir().unwrap();
        let hub = Arc::new(Hub::new(crate::db::open_in_memory().unwrap()));
        let code = hub
            .create_room("Shop", "", Some(text(project.path())), "review")
            .unwrap()
            .code;
        hub.conn()
            .execute(
                "UPDATE rooms SET worktree = ?2, folder = ?2 WHERE code = ?1",
                params![code, text(work.path())],
            )
            .unwrap();
        Self {
            hub,
            project,
            work,
            code,
        }
    }

    /// Launch an agent with `label` and return its member ID and key.
    fn launch(&self, code: &str, label: &str) -> (i64, String) {
        let id = self
            .hub
            .launch_test_agent(code, Provider::Claude, &[label])
            .unwrap();
        let key = self
            .hub
            .conn()
            .query_row("SELECT session_key FROM members WHERE id = ?1", [id], |r| {
                r.get(0)
            })
            .unwrap();
        (id, key)
    }

    fn member_folder(&self, id: i64) -> String {
        self.hub
            .conn()
            .query_row("SELECT folder FROM members WHERE id = ?1", [id], |r| {
                r.get(0)
            })
            .unwrap()
    }
}

fn text(path: &Path) -> &str {
    path.to_str().unwrap()
}

fn write(folder: &Path, path: &str, content: &str) {
    let file = folder.join(path);
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(file, content).unwrap();
}

#[test]
fn added_member_uses_the_room_folder() {
    let room = WorktreeRoom::new();
    let (id, _) = room.launch(&room.code, "Code");

    assert_eq!(room.member_folder(id), text(room.work.path()));
}

#[test]
fn uploads_and_attachments_stay_in_the_work_folder() {
    let room = WorktreeRoom::new();
    let (_, key) = room.launch(&room.code, "Code");

    let upload = room
        .hub
        .upload_user_file(&room.code, "notes.txt", None, b"notes")
        .unwrap();
    assert!(room.work.path().join(&upload.path).is_file());
    assert!(!room.project.path().join(&upload.path).exists());
    assert_eq!(room.hub.attachment_content(upload.id).unwrap().2, b"notes");

    write(room.work.path(), "plan.md", "# Plan");
    let reply = room.hub.attach(&key, "plan.md", None).unwrap();
    assert!(reply.contains("plan.md"), "{reply}");

    // An upload the agent also attached is still referenced, so it stays.
    room.hub.attach(&key, &upload.path, None).unwrap();
    room.hub.delete_unsent_file(&room.code, upload.id).unwrap();
    assert!(room.work.path().join(&upload.path).is_file());

    let unused = room
        .hub
        .upload_user_file(&room.code, "unused.txt", None, b"unused")
        .unwrap();
    room.hub.delete_unsent_file(&room.code, unused.id).unwrap();
    assert!(!room.work.path().join(&unused.path).exists());
}

#[test]
fn an_agent_outside_the_work_folder_reads_full_attachment_paths() {
    let room = WorktreeRoom::new();
    let (id, key) = room.launch(&room.code, "Code");
    let elsewhere = tempfile::tempdir().unwrap();
    room.hub
        .conn()
        .execute(
            "UPDATE members SET folder = ?2 WHERE id = ?1",
            params![id, text(elsewhere.path())],
        )
        .unwrap();
    let upload = room
        .hub
        .upload_user_file(&room.code, "notes.txt", None, b"notes")
        .unwrap();
    room.hub
        .post_user_with_attachments(&room.code, "@Claude read this", &[upload.id])
        .unwrap();

    let briefing = room.hub.read(&key).unwrap();

    let full = room.work.path().join(&upload.path);
    let full = text(&full).replace('\\', "/");
    assert!(briefing.contains(&full), "{briefing}");
}

#[tokio::test]
async fn deleting_the_room_removes_its_uploads_from_the_work_folder() {
    let room = WorktreeRoom::new();
    let upload = room
        .hub
        .upload_user_file(&room.code, "notes.txt", None, b"notes")
        .unwrap();
    assert!(room.work.path().join(&upload.path).is_file());

    room.hub.delete_room(&room.code).await.unwrap();

    assert!(!room.work.path().join(&upload.path).exists());
}

#[tokio::test]
async fn the_canvas_and_file_browser_read_the_work_folder() {
    let room = WorktreeRoom::new();
    write(
        room.work.path(),
        ".strix/canvas/Home/Work.html",
        "<p>work</p>",
    );
    write(
        room.project.path(),
        ".strix/canvas/Home/Project.html",
        "<p>project</p>",
    );
    write(room.work.path(), "only-in-work.txt", "work");
    write(room.project.path(), "only-in-project.txt", "project");

    let canvas = room.hub.canvas(&room.code).unwrap().to_string();
    assert!(canvas.contains("Work.html"), "{canvas}");
    assert!(!canvas.contains("Project.html"), "{canvas}");
    assert!(
        room.hub
            .canvas_file(&room.code, "Home", "Work.html")
            .is_ok()
    );

    let files = room
        .hub
        .project_files(&room.code, String::new(), String::new(), false)
        .await
        .unwrap();
    let files = json!(files).to_string();
    assert!(files.contains("only-in-work.txt"), "{files}");
    assert!(!files.contains("only-in-project.txt"), "{files}");
}

#[test]
fn a_design_briefing_lists_the_kit_of_the_work_folder() {
    let room = WorktreeRoom::new();
    write(
        room.work.path(),
        ".strix/canvas/_kit/kit.css",
        ".work-card {}",
    );
    write(
        room.project.path(),
        ".strix/canvas/_kit/kit.css",
        ".project-card {}",
    );
    let (_, key) = room.launch(&room.code, "Design");

    let briefing = room.hub.read(&key).unwrap();

    assert!(briefing.contains("work-card"), "{briefing}");
    assert!(!briefing.contains("project-card"), "{briefing}");
}

#[test]
fn the_watcher_and_environment_read_the_work_folder() {
    let room = WorktreeRoom::new();

    let active = room.hub.active_rooms().unwrap();
    assert_eq!(active[0].folder, room.work.path());
    let environment = room.hub.environment(&room.code).unwrap();
    assert_eq!(environment["folder"], Value::from(text(room.work.path())));
}

#[tokio::test]
async fn refreshing_a_worktree_room_reads_its_worktree() {
    let room = WorktreeRoom::new();
    let git = crate::git::find_program("git").unwrap();
    for (folder, branch) in [(&room.project, "main"), (&room.work, "room-branch")] {
        let status = std::process::Command::new(&git)
            .args(["init", "-q", "-b", branch])
            .current_dir(folder.path())
            .status()
            .unwrap();
        assert!(status.success());
    }
    let tools = Tools {
        git: Some(git),
        gh: None,
    };

    watch::refresh_room(&room.hub, &tools, &room.code)
        .await
        .unwrap();

    let environment = room.hub.environment(&room.code).unwrap();
    assert_eq!(environment["git"]["branch"], "room-branch");
}

#[test]
fn missing_worktree_does_not_mark_the_project_missing() {
    let room = WorktreeRoom::new();
    let gone = room.work.path().join("removed");
    room.hub
        .conn()
        .execute(
            "UPDATE rooms SET worktree = ?2, folder = ?2 WHERE code = ?1",
            params![room.code, text(&gone)],
        )
        .unwrap();

    let info = room.hub.room_info(&room.code).unwrap();

    assert!(!info.folder_missing);
    assert!(info.work_folder_missing);
}

#[test]
fn moving_a_project_never_moves_worktree_room_members() {
    let room = WorktreeRoom::new();
    let (apart, _) = room.launch(&room.code, "Code");
    let plain = room
        .hub
        .create_room("Plain", "", Some(text(room.project.path())), "review")
        .unwrap();
    let (moving, _) = room.launch(&plain.code, "Code");
    let project = plain.project_id.unwrap();
    let change = |folder: &Path| {
        let change = ProjectChange {
            name: None,
            folder: Some(text(folder).to_string()),
        };
        room.hub.update_project(project, &change).unwrap();
    };
    let moves = |code: &str| {
        let messages = room.hub.messages(code, 0).unwrap();
        messages
            .iter()
            .filter(|m| m.body.starts_with("Project folder moved"))
            .count()
    };

    // Onto the work folder and back: only the plain room's agent follows.
    change(room.work.path());
    change(room.project.path());

    assert_eq!(room.member_folder(apart), text(room.work.path()));
    assert_eq!(room.member_folder(moving), text(room.project.path()));
    assert_eq!((moves(&room.code), moves(&plain.code)), (0, 2));
    let info = room.hub.room_info(&room.code).unwrap();
    assert_eq!(info.work_folder.as_deref(), Some(text(room.work.path())));
}
