//! Attachments, canvas, git branches and PR: run with real git repo in the folder
//! Temporary and a fake `gh` command.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::too_many_lines,
    clippy::disallowed_methods,
    reason = "a test may panic, lock directly and run one long scenario"
)]

use std::sync::Arc;
#[cfg(unix)]
use std::{path::Path, process::Command};
use strix::hub::MessageKind;

#[cfg(unix)]
use strix::watch::{self, ActiveRoom, Tools};
use strix::{db, git::PrState, hub::Hub};

fn hub() -> Arc<Hub> {
    Arc::new(Hub::new(db::open_in_memory().unwrap()))
}

/// Add a member of `app` to the room holding `label`; return member_key.
fn join_as(hub: &Hub, code: &str, app: &str, label: &str) -> String {
    let (id, key) = hub.add_test_member(code, app).unwrap();
    hub.set_test_labels(id, &[label]).unwrap();
    key
}

#[cfg(unix)]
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
    std::fs::write(proj.path().join("docs/plan.md"), "# Plan").unwrap();
    let room = hub
        .create_room(
            "",
            "design checkout",
            Some(proj.path().to_str().unwrap()),
            "review",
        )
        .unwrap();
    let key = join_as(&hub, &room.code, "claude_code", "Planning");

    let r = hub
        .attach(&key, "docs/plan.md", Some("three steps"))
        .unwrap();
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
    assert_eq!(bytes, "# Plan".as_bytes());

    let msgs = hub.messages(&room.code, 0).unwrap();
    assert!(
        msgs.iter()
            .any(|m| m.body == "FILE docs/plan.md three steps")
    );
    assert!(hub.attach(&key, "khong-co.md", None).is_err());
}

#[test]
fn canvas_comment_goes_to_the_design_member() {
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
            "design checkout",
            Some(proj.path().to_str().unwrap()),
            "review",
        )
        .unwrap();
    let designer = join_as(&hub, &room.code, "claude_code", "Design");
    let coder = join_as(&hub, &room.code, "antigravity", "Code");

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
    )
    .unwrap();
    let msgs = hub.messages(&room.code, 0).unwrap();
    let last = msgs.last().unwrap();
    assert_eq!(
        last.body,
        "@Claude [.strix/canvas/checkout/Main.html, button.pay] cao 56px"
    );
    // Only the Design member is awakened; the other member reads the next turn.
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
            "split payments",
            Some(proj.path().to_str().unwrap()),
            "review",
        )
        .unwrap();
    let key = join_as(&hub, &room.code, "claude_code", "Code");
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
    // A PR was linked, so the room should contain a notice.
    assert!(
        hub.save_pr(room.id, "a/shop", &base, "agent")
            .unwrap()
            .unwrap()
            .starts_with("Tracking PR #12")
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
        Some("PR #12: CI failed (test_refund).")
    );
    let msgs = hub.messages(&room.code, 0).unwrap();
    assert_eq!(msgs.last().unwrap().kind, MessageKind::Event);
    assert_eq!(
        msgs.last().unwrap().body,
        "PR #12: CI failed (test_refund)."
    );

    assert_eq!(hub.link_pr_user(&room.code, "#14").unwrap(), "a/shop#14");
    assert!(hub.link_pr_user(&room.code, "abc").is_err());
}

#[cfg(unix)]
#[tokio::test]
async fn reads_git_branch_and_prs_with_gh() {
    use std::os::unix::fs::PermissionsExt;

    if strix::git::find_program("git").is_none() {
        return;
    }
    let hub = std::sync::Arc::new(hub());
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
        .create_room("", "split payments", Some(p.to_str().unwrap()), "review")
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

    // PR merged without a question in the next round.
    std::fs::write(&log, "").unwrap();
    watch::check_room(&hub, &tools, &active, true)
        .await
        .unwrap();
    let calls = std::fs::read_to_string(&log).unwrap();
    assert!(!calls.contains("pr view 9"), "{calls}");

    // Canvas: add files, and the number of versions increases.
    let v0 = hub.canvas_version(room.id);
    std::fs::create_dir_all(p.join(".strix/canvas/checkout")).unwrap();
    std::fs::write(p.join(".strix/canvas/checkout/Main.html"), "<p>x</p>").unwrap();
    std::fs::write(&log, "").unwrap();
    let checked = watch::check_room(&hub, &tools, &active, false)
        .await
        .unwrap();
    assert_eq!(hub.canvas_version(room.id), v0 + 1);
    // The branch did not move, so an unforced round leaves PRs alone.
    assert!(!checked);
    assert_eq!(std::fs::read_to_string(&log).unwrap(), "");
    // Without git only the canvas is checked.
    assert!(
        !watch::check_room(&hub, &Tools::default(), &active, true)
            .await
            .unwrap()
    );
}
