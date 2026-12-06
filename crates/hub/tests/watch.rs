//! Tệp đính kèm, canvas, nhánh git và PR: chạy với repo git thật trong thư mục
//! tạm và một lệnh `gh` giả.

use std::{path::Path, process::Command, sync::Arc};

use strix::{
    db,
    git::PrState,
    hub::{Hub, JoinArgs},
    watch::{self, ActiveRoom, Tools},
};

fn hub() -> Arc<Hub> {
    Arc::new(Hub::new(
        db::open_in_memory().unwrap(),
        "http://127.0.0.1:7777",
    ))
}

fn key_of(briefing: &str) -> String {
    let i = briefing.find("mk_").expect("member_key trong gói bối cảnh");
    briefing[i..i + 13].to_string()
}

/// Vào phòng và nhận vai; trả về member_key.
fn join_as(hub: &Hub, code: &str, folder: Option<&str>, role: &str) -> String {
    let b = hub
        .join(JoinArgs {
            room: code,
            app: "claude_code",
            label: None,
            model: None,
            folder,
            member_key: None,
        })
        .unwrap();
    let key = key_of(&b);
    let m = hub.member(&key).unwrap();
    hub.assign_role(m.id, Some(role)).unwrap();
    key
}

fn git(dir: &Path, args: &[&str]) {
    let ok = Command::new("git")
        .args(args)
        .current_dir(dir)
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@t")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@t")
        .output()
        .unwrap()
        .status
        .success();
    assert!(ok, "git {args:?}");
}

#[test]
fn attachments_inside_and_outside_project() {
    let hub = hub();
    let proj = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(proj.path().join("docs")).unwrap();
    std::fs::write(proj.path().join("docs/plan.md"), "# Kế hoạch").unwrap();
    let room = hub
        .create_room(
            "",
            "thiết kế checkout",
            Some(proj.path().to_str().unwrap()),
            "review",
        )
        .unwrap();
    let key = join_as(
        &hub,
        &room.code,
        Some(proj.path().to_str().unwrap()),
        "Architect",
    );

    let r = hub.attach(&key, "docs/plan.md", Some("ba bước")).unwrap();
    assert!(r.contains("docs/plan.md"), "{r}");

    let outside = tempfile::tempdir().unwrap();
    let img = outside.path().join("mock.png");
    std::fs::write(&img, b"\x89PNG").unwrap();
    hub.attach(&key, img.to_str().unwrap(), None).unwrap();
    assert!(proj.path().join(".strix/files/mock.png").is_file());

    let files = hub.attachments(&room.code).unwrap();
    assert_eq!(files.len(), 2);
    assert_eq!(files[0].path, ".strix/files/mock.png");
    assert_eq!(files[0].mime, "image/png");
    let (_, mime, bytes) = hub.attachment_content(files[1].id).unwrap();
    assert!(mime.starts_with("text/markdown"));
    assert_eq!(bytes, "# Kế hoạch".as_bytes());

    let msgs = hub.messages(&room.code, 0).unwrap();
    assert!(msgs.iter().any(|m| m.body == "FILE docs/plan.md ba bước"));
    assert!(hub.attach(&key, "khong-co.md", None).is_err());
}

#[test]
fn canvas_comment_goes_to_designer() {
    let hub = hub();
    let proj = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(proj.path().join(".strix/canvas/checkout")).unwrap();
    std::fs::write(
        proj.path().join(".strix/canvas/checkout/Main.html"),
        "<button class=pay>Pay</button>",
    )
    .unwrap();
    let room = hub
        .create_room(
            "",
            "thiết kế checkout",
            Some(proj.path().to_str().unwrap()),
            "review",
        )
        .unwrap();
    let designer = join_as(&hub, &room.code, None, "Designer");
    let coder = join_as(&hub, &room.code, None, "Coder");

    let c = hub.canvas(&room.code).unwrap();
    assert_eq!(c["pages"][0]["name"], "checkout");
    assert_eq!(c["pages"][0]["boards"][0]["file"], "Main.html");
    assert!(hub.canvas_file(&room.code, "checkout", "Main.html").is_ok());
    assert!(hub.canvas_file(&room.code, "..", "Main.html").is_err());

    hub.canvas_comment(
        &room.code,
        "checkout",
        "Main.html",
        Some("button.pay"),
        "cao 56px",
        None,
    )
    .unwrap();
    let msgs = hub.messages(&room.code, 0).unwrap();
    let last = msgs.last().unwrap();
    assert_eq!(
        last.body,
        "@Designer [.strix/canvas/checkout/Main.html, button.pay] cao 56px"
    );
    // Chỉ Designer được đánh thức; Coder đọc ở lượt sau.
    let d = hub.read(&designer).unwrap();
    assert!(d.contains("cao 56px"), "{d}");
    let _ = coder;
}

#[test]
fn pr_changes_become_room_events() {
    let hub = hub();
    let proj = tempfile::tempdir().unwrap();
    let room = hub
        .create_room(
            "",
            "tách payments",
            Some(proj.path().to_str().unwrap()),
            "review",
        )
        .unwrap();
    let key = join_as(&hub, &room.code, None, "Coder");
    hub.save_git(room.id, &Default::default(), Some("a/shop"))
        .unwrap();

    hub.post_agent(
        &key,
        "DONE PR #12, xem https://github.com/b/lib/pull/3",
        None,
    )
    .unwrap();
    let prs = hub.room_prs(room.id).unwrap();
    let mut got: Vec<(String, i64)> = prs.iter().map(|p| (p.repo.clone(), p.number)).collect();
    got.sort();
    assert_eq!(got, vec![("a/shop".into(), 12), ("b/lib".into(), 3)]);

    let base = PrState {
        number: 12,
        title: "Split payments".into(),
        state: "open".into(),
        checks: "pending".into(),
        ..Default::default()
    };
    // Lần đọc đầu của PR đã gắn: báo đã gắn.
    assert!(
        hub.save_pr(room.id, "a/shop", &base, "agent")
            .unwrap()
            .unwrap()
            .starts_with("Đã gắn PR #12")
    );
    assert_eq!(
        hub.save_pr(room.id, "a/shop", &base, "agent").unwrap(),
        None
    );
    let mut fail = base.clone();
    fail.checks = "fail".into();
    fail.failing = "test_refund".into();
    assert_eq!(
        hub.save_pr(room.id, "a/shop", &fail, "agent")
            .unwrap()
            .as_deref(),
        Some("PR #12: CI lỗi (test_refund).")
    );
    let msgs = hub.messages(&room.code, 0).unwrap();
    assert_eq!(msgs.last().unwrap().kind, "event");
    assert_eq!(msgs.last().unwrap().body, "PR #12: CI lỗi (test_refund).");

    assert_eq!(hub.link_pr_user(&room.code, "#14").unwrap(), "a/shop#14");
    assert!(hub.link_pr_user(&room.code, "abc").is_err());
}

#[test]
fn secretary_can_be_toggled_per_room() {
    let hub = hub();
    let room = hub.create_room("", "việc", None, "review").unwrap();
    hub.set_secretary(&room.code, true).unwrap();
    assert!(hub.secretary_job(room.id).unwrap().is_some());
    assert_eq!(hub.environment(&room.code).unwrap()["secretary"], true);
    hub.set_secretary(&room.code, false).unwrap();
    assert!(hub.secretary_job(room.id).unwrap().is_none());
    assert_eq!(hub.environment(&room.code).unwrap()["secretary"], false);
    // Tắt rồi thì tin không @ đi thẳng vào phòng.
    assert_eq!(hub.user_message(&room.code, "chào").unwrap().0, "post");
}

#[cfg(unix)]
#[tokio::test]
async fn reads_git_branch_and_prs_with_gh() {
    use std::os::unix::fs::PermissionsExt;

    if strix::git::find_program("git").is_none() {
        return;
    }
    let hub = hub();
    let proj = tempfile::tempdir().unwrap();
    let p = proj.path();
    git(p, &["init", "-q", "-b", "feat/payment"]);
    git(
        p,
        &[
            "remote",
            "add",
            "origin",
            "git@github.com:startfirstbyte/api-server.git",
        ],
    );
    std::fs::write(p.join("a.txt"), "a").unwrap();
    git(p, &["add", "."]);
    git(p, &["commit", "-qm", "a"]);
    std::fs::write(p.join("b.txt"), "b").unwrap();

    let bin = tempfile::tempdir().unwrap();
    let gh = bin.path().join("gh");
    let log = bin.path().join("log");
    std::fs::write(
        &gh,
        format!(
            "#!/bin/sh\necho \"$@\" >> {}\ncase \"$2\" in\n list) echo '[{{\"number\":12,\"title\":\"Split payments\",\"url\":\"u\",\"state\":\"OPEN\",\"isDraft\":false,\"reviewDecision\":\"\",\"mergeable\":\"MERGEABLE\",\"additions\":842,\"deletions\":120,\"comments\":[],\"statusCheckRollup\":[{{\"name\":\"test_refund\",\"status\":\"COMPLETED\",\"conclusion\":\"FAILURE\"}}]}}]' ;;\n view) echo '{{\"number\":9,\"title\":\"Apple Pay\",\"state\":\"MERGED\"}}' ;;\nesac\n",
            log.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&gh, std::fs::Permissions::from_mode(0o755)).unwrap();

    let room = hub
        .create_room("", "tách payments", Some(p.to_str().unwrap()), "review")
        .unwrap();
    hub.link_pr(room.id, "startfirstbyte/api-server", 9, "user")
        .unwrap();
    let tools = Tools {
        git: strix::git::find_program("git"),
        gh: Some(gh),
    };
    let active = ActiveRoom {
        id: room.id,
        folder: p.to_path_buf(),
    };
    assert!(hub.active_rooms().unwrap().iter().any(|r| r.id == room.id));
    watch::check_room(&hub, &tools, &active, true)
        .await
        .unwrap();

    let env = hub.environment(&room.code).unwrap();
    assert_eq!(env["git"]["branch"], "feat/payment");
    assert_eq!(env["git"]["repo"], "startfirstbyte/api-server");
    assert_eq!(env["git"]["dirty"], 1);
    let prs = env["prs"].as_array().unwrap();
    assert_eq!(prs.len(), 2);
    assert_eq!(prs[0]["number"], 12);
    assert_eq!(prs[0]["checks"], "fail");
    assert_eq!(prs[0]["linked_by"], "branch");
    assert_eq!(prs[1]["state"], "merged");
    let calls = std::fs::read_to_string(&log).unwrap();
    assert!(
        calls.contains("pr list --repo startfirstbyte/api-server --head feat/payment"),
        "{calls}"
    );

    // PR đã merge không hỏi lại ở vòng sau.
    std::fs::write(&log, "").unwrap();
    watch::check_room(&hub, &tools, &active, true)
        .await
        .unwrap();
    let calls = std::fs::read_to_string(&log).unwrap();
    assert!(!calls.contains("pr view 9"), "{calls}");

    // Canvas: thêm file thì số phiên bản tăng.
    let v0 = hub.canvas_version(room.id);
    std::fs::create_dir_all(p.join(".strix/canvas/checkout")).unwrap();
    std::fs::write(p.join(".strix/canvas/checkout/Main.html"), "<p>x</p>").unwrap();
    watch::check_room(&hub, &tools, &active, false)
        .await
        .unwrap();
    assert_eq!(hub.canvas_version(room.id), v0 + 1);
}
