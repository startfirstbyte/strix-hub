use super::*;
use crate::{
    agents::{Provider, RunningTurns, admit_agent_turn},
    hub::{NewRoomProvider, RoomInfo},
};
use std::sync::Arc;
use tokio_util::sync::CancellationToken;

fn team() -> [NewRoomProvider; 1] {
    [NewRoomProvider {
        provider: "claude".into(),
        master: true,
        label_ids: vec![],
        model: None,
        effort: None,
    }]
}

struct General {
    hub: Arc<Hub>,
    room: RoomInfo,
    dir: PathBuf,
    member: i64,
    key: String,
    _base: tempfile::TempDir,
}

fn general() -> General {
    let base = tempfile::tempdir().unwrap();
    let hub = Hub::with_test_general_root(base.path());
    let room = hub.create_labels_room("  ", &team()).unwrap();
    let dir = hub.general_root.join(&room.code);
    let member = hub.members(&room.code).unwrap()[0].id;
    let key = hub.agent_job(member).unwrap().unwrap().key;
    General {
        hub: Arc::new(hub),
        room,
        dir,
        member,
        key,
        _base: base,
    }
}

#[test]
fn general_root_is_outside_the_data_dir() {
    let parent = tempfile::tempdir().unwrap();
    assert_eq!(
        general_root_for(&parent.path().join("Strix")),
        parent.path().join("Strix-general")
    );
}

#[test]
fn create_general_room_creates_scratch_and_sets_room_info() {
    let g = general();
    let r = &g.room;
    assert!(r.general && r.folder.is_none() && r.project.is_none() && r.project_id.is_none());
    assert!(r.work_folder.is_none() && !r.folder_missing && !r.work_folder_missing);
    assert_eq!(
        r.permission_mode,
        Some(crate::permissions::RoomPermissionMode::Auto)
    );
    assert_eq!(g.hub.agent_job(g.member).unwrap().unwrap().folder, g.dir);
    assert_eq!(fs::read_dir(&g.dir).unwrap().count(), 0);
    let env = g.hub.environment(&r.code).unwrap();
    for field in ["project", "project_id", "folder", "git"] {
        assert_eq!(env.get(field), Some(&serde_json::Value::Null));
    }
    assert_eq!(env["prs"], serde_json::json!([]));
    assert!(env["members"][0]["folder"].is_null());
}

#[tokio::test]
async fn create_general_room_rejects_worktree() {
    let h = Arc::new(Hub::new(crate::db::open_in_memory().unwrap()));
    assert_eq!(
        h.create_worktree_room("  ", &team())
            .await
            .unwrap_err()
            .to_string(),
        "A Git worktree requires a project folder"
    );
    assert!(!h.general_root.exists());
    assert!(h.list_rooms().unwrap().is_empty());
}

#[test]
fn create_general_room_cleans_up_scratch_on_failure() {
    let g = general();
    let mut bad = team();
    bad[0].label_ids.push(99999);
    assert!(g.hub.create_labels_room("", &bad).is_err());
    assert_eq!(fs::read_dir(&g.hub.general_root).unwrap().count(), 1);
    assert!(g.dir.is_dir());
    assert_eq!(g.hub.list_rooms().unwrap().len(), 1);
}

#[test]
fn general_room_storage_and_project_folder_split() {
    let g = general();
    assert_eq!(g.hub.room_storage_folder(g.room.id).unwrap(), Some(g.dir));
    assert!(g.hub.room_project_folder(g.room.id).unwrap().is_none());
}

#[test]
fn active_rooms_excludes_general_rooms() {
    let g = general();
    g.hub.post_user(&g.room.code, "Hello").unwrap();
    assert!(g.hub.active_rooms().unwrap().is_empty());
    g.hub.set_test_labels(g.member, &["Design"]).unwrap();
    assert!(!g.hub.read(&g.key).unwrap().contains("## Design kit"));
}

#[test]
fn general_room_uploads_preview_and_unsent_delete() {
    let g = general();
    let upload = g
        .hub
        .upload_user_file(&g.room.code, "test.txt", None, b"hello")
        .unwrap();
    assert!(g.dir.join(&upload.path).is_file());
    assert_eq!(g.hub.attachment_content(upload.id).unwrap().2, b"hello");
    g.hub.delete_unsent_file(&g.room.code, upload.id).unwrap();
    assert!(!g.dir.join(upload.path).exists());
}

#[test]
fn general_room_agent_attach_works_in_scratch() {
    let g = general();
    fs::write(g.dir.join("notes.txt"), "notes").unwrap();
    assert!(
        g.hub
            .attach(&g.key, "notes.txt", None)
            .unwrap()
            .contains("notes.txt")
    );
}

#[tokio::test]
async fn general_room_rejects_project_only_operations() {
    let g = general();
    let h = &g.hub;
    let code = &g.room.code;
    assert_eq!(h.canvas(code).unwrap()["pages"], serde_json::json!([]));
    assert!(h.canvas_file(code, "Home", "View.html").is_err());
    assert_eq!(
        h.canvas_comment(code, "Home", "View.html", None, "change")
            .unwrap_err()
            .to_string(),
        "The room has no project folder"
    );
    assert!(
        h.project_files(code, String::new(), String::new(), false)
            .await
            .is_err()
    );
    fs::write(g.dir.join("notes.txt"), "notes").unwrap();
    assert!(h.link_project_file(code, "notes.txt", true).is_err());
}

#[test]
fn general_room_add_remove_and_relabel_member() {
    let g = general();
    fs::remove_dir(&g.dir).unwrap();
    let id = g
        .hub
        .launch_test_agent(&g.room.code, Provider::Codex, &["Code"])
        .unwrap();
    assert!(g.dir.is_dir());
    assert_eq!(g.hub.agent_job(id).unwrap().unwrap().folder, g.dir);
    g.hub.set_test_labels(id, &["Planning"]).unwrap();
    g.hub.remove_member(id).unwrap();
    assert_eq!(g.hub.members(&g.room.code).unwrap().len(), 1);
}

#[test]
fn general_room_member_lifecycle_and_task_actions() {
    let g = general();
    g.hub.restart_agent(g.member).unwrap();
    g.hub.resume_agent(g.member).unwrap();
    let worker = g
        .hub
        .launch_test_agent(&g.room.code, Provider::Codex, &["Code"])
        .unwrap();
    let key = g.hub.agent_job(worker).unwrap().unwrap().key;
    let task = |title: &str| crate::tasks::TaskSpec {
        ref_id: None,
        provider: Some("codex".into()),
        label: "Code".into(),
        title: title.into(),
        brief: None,
        after: None,
    };
    g.hub
        .create_tasks(&g.key, &[task("First"), task("Second")])
        .unwrap();
    g.hub.dispatch_for_test(&g.room.code);
    let plan = g.hub.room_tasks(&g.room.code).unwrap().remove(0);
    let id = plan.tasks[0].id;
    g.hub
        .begin_task_turn(worker, &g.hub.turn_start(worker).unwrap())
        .unwrap();
    g.hub
        .update_task(&key, id, "blocked", None, Some("retry"))
        .unwrap();
    g.hub.task_action(id, "retry").unwrap();
    g.hub.task_action(id, "done").unwrap();
    g.hub.task_action(plan.tasks[1].id, "cancel").unwrap();
    assert_eq!(g.hub.agent_job(worker).unwrap().unwrap().folder, g.dir);
    assert_eq!(g.hub.agent_job(g.member).unwrap().unwrap().folder, g.dir);
}

#[test]
fn general_room_recreates_missing_scratch_dir() {
    let g = general();
    fs::remove_dir(&g.dir).unwrap();
    g.hub
        .upload_user_file(&g.room.code, "test.txt", None, b"x")
        .unwrap();
    assert!(g.dir.is_dir());
    fs::remove_dir_all(&g.dir).unwrap();
    g.hub.post_user(&g.room.code, "Hello").unwrap();
    let (job, _) = admit_agent_turn(
        &g.hub,
        &mut RunningTurns::new(),
        g.member,
        &CancellationToken::new(),
    )
    .unwrap()
    .unwrap();
    assert_eq!(job.folder, g.dir);
    assert!(g.dir.is_dir());
}

#[tokio::test]
async fn general_room_never_recreates_scratch_after_delete() {
    let g = general();
    g.hub.delete_room(&g.room.code).await.unwrap();
    assert!(
        g.hub
            .upload_user_file(&g.room.code, "test.txt", None, b"x")
            .is_err()
    );
    assert!(g.hub.attach(&g.key, "test.txt", None).is_err());
    assert!(g.hub.begin_answer_run(g.member, 1).is_err());
    assert!(g.hub.room_storage_folder(g.room.id).unwrap().is_none());
    assert!(!g.dir.exists());
}

#[tokio::test]
async fn general_room_late_turn_after_delete_leaves_no_scratch() {
    let g = general();
    g.hub.open_test_turn(g.member).unwrap();
    g.hub.delete_room(&g.room.code).await.unwrap();
    assert!(
        g.hub
            .finish_test_turn(g.member, "late")
            .ok()
            .flatten()
            .is_none()
    );
    assert!(!g.dir.exists());
}

#[tokio::test]
async fn delete_general_room_stops_turns_and_removes_scratch() {
    let g = general();
    let other = g.hub.create_labels_room("", &team()).unwrap();
    g.hub
        .upload_user_file(&g.room.code, "test.txt", None, b"x")
        .unwrap();
    let cancel = CancellationToken::new();
    let exit = CancellationToken::new();
    g.hub
        .agent_runs
        .lock()
        .unwrap()
        .insert(g.member, cancel.clone());
    g.hub
        .turn_exits
        .lock()
        .unwrap()
        .insert(g.member, exit.clone());
    let finish = async {
        tokio::time::timeout(std::time::Duration::from_secs(3), cancel.cancelled())
            .await
            .unwrap();
        assert!(g.dir.is_dir());
        exit.cancel();
    };
    let (result, ()) = tokio::join!(g.hub.delete_room(&g.room.code), finish);
    result.unwrap();
    assert!(!g.dir.exists());
    assert!(g.hub.general_root.join(other.code).is_dir());
}

#[tokio::test]
async fn delete_general_room_waits_for_answer_runs() {
    let g = general();
    let message = g.hub.post_user(&g.room.code, "@Claude Hello").unwrap();
    g.hub.queued_notice.lock().unwrap().insert(g.member);
    fs::remove_dir(&g.dir).unwrap();
    let answer = g.hub.begin_answer_run(g.member, message).unwrap();
    assert_eq!(answer.folder, g.dir);
    let finish = async {
        tokio::time::timeout(std::time::Duration::from_secs(3), answer.cancel.cancelled())
            .await
            .unwrap();
        assert!(g.dir.is_dir());
        drop(answer);
    };
    let (result, ()) = tokio::join!(g.hub.delete_room(&g.room.code), finish);
    result.unwrap();
    assert!(!g.dir.exists());
}

#[tokio::test]
async fn delete_general_room_refuses_path_outside_general_root() {
    let g = general();
    let outside = tempfile::tempdir().unwrap();
    g.hub
        .conn()
        .execute(
            "UPDATE rooms SET folder=?1",
            [outside.path().to_str().unwrap()],
        )
        .unwrap();
    assert!(
        g.hub
            .upload_user_file(&g.room.code, "test.txt", None, b"x")
            .is_err()
    );
    g.hub.delete_room(&g.room.code).await.unwrap();
    assert!(outside.path().is_dir());
}

#[cfg(unix)]
#[tokio::test]
async fn delete_general_room_refuses_symlink() {
    let g = general();
    let outside = tempfile::tempdir().unwrap();
    fs::remove_dir(&g.dir).unwrap();
    std::os::unix::fs::symlink(outside.path(), &g.dir).unwrap();
    assert!(
        g.hub
            .upload_user_file(&g.room.code, "test.txt", None, b"x")
            .is_err()
    );
    g.hub.delete_room(&g.room.code).await.unwrap();
    assert!(g.dir.is_symlink() && outside.path().is_dir());
}

#[tokio::test]
async fn folderless_room_attachments_do_not_break_cleanup() {
    let g = general();
    let legacy = g.hub.create_room("legacy", "", None, "review").unwrap();
    assert!(!legacy.general);
    assert!(g.hub.room_storage_folder(legacy.id).unwrap().is_none());
    g.hub.conn().execute("INSERT INTO attachments(room_id,path,name,mime,bytes,sha256) VALUES(?1,'a','a','text/plain',1,'x')",[legacy.id]).unwrap();
    let upload = g
        .hub
        .upload_user_file(&g.room.code, "test.txt", None, b"x")
        .unwrap();
    g.hub.delete_unsent_file(&g.room.code, upload.id).unwrap();
    assert!(!g.dir.join(upload.path).exists());
    g.hub.delete_room(&legacy.code).await.unwrap();
}

#[test]
fn general_room_links_no_pull_requests() {
    let g = general();
    let url = "https://github.com/example/repo/pull/42";
    g.hub.post_user(&g.room.code, url).unwrap();
    assert_eq!(
        g.hub
            .link_pr_user(&g.room.code, url)
            .unwrap_err()
            .to_string(),
        "Pull requests need a project room"
    );
    assert!(g.hub.room_prs(g.room.id).unwrap().is_empty());
    assert!(!g.hub.git_kicked.lock().unwrap().contains(&g.room.id));
}

#[test]
fn general_room_writes_no_project_scoped_rows() {
    let g = general();
    for table in ["projects", "permission_rules", "skill_script_trusts"] {
        let count: i64 = g
            .hub
            .conn()
            .query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0))
            .unwrap();
        assert_eq!(count, 0, "{table}");
    }
}

#[tokio::test]
async fn project_actions_do_not_affect_general_rooms() {
    let g = general();
    let project = g
        .hub
        .create_labels_room(g.dir.to_str().unwrap(), &team())
        .unwrap();
    g.hub
        .delete_project(project.project_id.unwrap())
        .await
        .unwrap();
    assert!(g.hub.room_info(&g.room.code).unwrap().general);
    assert_eq!(g.hub.agent_job(g.member).unwrap().unwrap().folder, g.dir);
    assert!(g.dir.is_dir());
}

#[tokio::test]
async fn delete_general_room_preserves_a_directory_used_by_a_project() {
    let g = general();
    g.hub
        .create_labels_room(g.dir.to_str().unwrap(), &team())
        .unwrap();
    g.hub.delete_room(&g.room.code).await.unwrap();
    assert!(g.dir.is_dir());
}

#[test]
fn general_room_survives_hub_restart() {
    let base = tempfile::tempdir().unwrap();
    let path = base.path().join("hub.db");
    let open = || Hub::for_data_dir(crate::db::open(&path).unwrap(), &base.path().join("data"));
    let h = open();
    let room = h.create_labels_room("", &team()).unwrap();
    let dir = h.room_storage_folder(room.id).unwrap().unwrap();
    fs::write(dir.join("notes.txt"), "notes").unwrap();
    drop(h);
    let h = open();
    assert!(h.room_info(&room.code).unwrap().general);
    assert_eq!(
        fs::read_to_string(
            h.room_storage_folder(room.id)
                .unwrap()
                .unwrap()
                .join("notes.txt")
        )
        .unwrap(),
        "notes"
    );
}

#[test]
fn general_rooms_do_not_share_writer_lock() {
    let g = general();
    fs::create_dir(g.hub.general_root.join(".git")).unwrap();
    let other = g.hub.create_test_general_room();
    let mut running = RunningTurns::new();
    for room in [&g.room, &other] {
        let member = g.hub.members(&room.code).unwrap()[0].id;
        g.hub.grant_full_access(&room.code).unwrap();
        g.hub
            .post_user_to_write(&room.code, "@Claude write notes")
            .unwrap();
        let admitted =
            admit_agent_turn(&g.hub, &mut running, member, &CancellationToken::new()).unwrap();
        assert!(admitted.is_some());
        assert!(running[&member].1);
    }
}

#[test]
fn general_room_rejects_skill_documents() {
    let g = general();
    fs::write(g.dir.join("notes.md"), "abc").unwrap();
    let proposal = crate::skills::SkillProposal {
        name: "Notes".into(),
        description: "For notes".into(),
        instructions: "Read notes".into(),
        documents: vec!["notes.md".into()],
    };
    let error = g.hub.propose_skill(&g.key, &proposal).unwrap_err();
    assert!(error.to_string().contains("no project folder"), "{error}");
}

#[test]
fn general_room_cleanup_releases_locks_and_preserves_reused_paths() {
    let g = general();
    fs::write(g.dir.join("old"), b"old").unwrap();
    g.hub
        .conn()
        .execute("DELETE FROM rooms WHERE id = ?1", [g.room.id])
        .unwrap();

    let trash = g.hub.detach_scratch(&g.room.code, &g.dir).unwrap();
    assert!(g.hub.db.try_lock().is_ok());
    assert!(g.hub.files.try_lock().is_ok());
    assert!(trash.path().join(&g.room.code).join("old").is_file());
    fs::create_dir(&g.dir).unwrap();
    fs::write(g.dir.join("new"), b"new").unwrap();
    trash.close().unwrap();
    assert!(g.dir.join("new").is_file());
}

#[test]
fn general_room_chat_turn_uses_general_prompt_and_scratch_cwd() {
    let g = general();
    g.hub.set_test_labels(g.member, &["Design"]).unwrap();
    g.hub.post_user(&g.room.code, "Hello").unwrap();
    let (job, _) = admit_agent_turn(
        &g.hub,
        &mut RunningTurns::new(),
        g.member,
        &CancellationToken::new(),
    )
    .unwrap()
    .unwrap();
    assert!(job.is_general && !job.can_write && job.can_request_write);
    assert_eq!(job.folder, g.dir);
    let prompt = crate::agents::prompt(&job);
    assert!(prompt.contains("scratch folder for this room"));
    assert!(prompt.contains("hub_request_write"));
    for forbidden in [
        "project folder",
        "hub_review_diff",
        "hub_permission_request",
    ] {
        assert!(!prompt.contains(forbidden), "{prompt}");
    }
    assert!(!g.hub.read(&job.key).unwrap().contains("## Design kit"));
}

#[test]
fn general_room_answer_run_lists_only_same_room_members() {
    let g = general();
    let other = g.hub.create_test_general_room();
    let teammate = g
        .hub
        .launch_test_agent(&g.room.code, Provider::Codex, &["Code"])
        .unwrap();
    g.hub.open_test_turn(teammate).unwrap();
    g.hub
        .open_test_turn(g.hub.members(&other.code).unwrap()[0].id)
        .unwrap();
    let message = g.hub.post_user(&g.room.code, "@Claude Hello").unwrap();
    g.hub.queued_notice.lock().unwrap().insert(g.member);
    let answer = g.hub.begin_answer_run(g.member, message).unwrap();
    assert_eq!(answer.folder, g.dir);
    assert!(answer.prompt.contains("scratch folder"));
    assert!(answer.prompt.contains("Codex, this room: running a turn"));
    assert!(!answer.prompt.contains("another room"));
    assert!(!answer.prompt.contains("project folder"));
}

#[test]
fn general_room_allows_full_access() {
    let g = general();
    g.hub.grant_full_access(&g.room.code).unwrap();
    g.hub
        .post_user_to_write(&g.room.code, "@Claude write notes")
        .unwrap();
    let cancel = CancellationToken::new();
    let (job, _) = admit_agent_turn(&g.hub, &mut RunningTurns::new(), g.member, &cancel)
        .unwrap()
        .unwrap();
    assert_eq!(
        job.permission_mode,
        Some(crate::permissions::RoomPermissionMode::FullAccess)
    );
    assert!(job.can_write && g.hub.holds_full_access(g.room.id, g.member));
    g.hub.clear_full_access(&g.room.code).unwrap();
    assert!(cancel.is_cancelled());
    assert!(!g.hub.holds_full_access(g.room.id, g.member));
}
