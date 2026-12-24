use super::*;

#[test]
fn agents_can_find_attachments_by_name_and_from_another_folder() {
    let proj = tempfile::tempdir().unwrap();
    let elsewhere = tempfile::tempdir().unwrap();
    let h = Hub::new(crate::db::open_in_memory().unwrap());
    let folder = proj.path().to_str().unwrap();
    let room = h
        .create_room("", "worktree", Some(folder), "review")
        .unwrap();
    let a = h
        .upload_user_file(&room.code, "báo cáo.txt", None, b"x")
        .unwrap();
    h.post_user_with_attachments(&room.code, "", &[a.id])
        .unwrap();
    let join = |folder: &str| {
        let (id, key) = h.add_test_member(&room.code, "claude_code").unwrap();
        h.conn()
            .execute(
                "UPDATE members SET folder = ?2 WHERE id = ?1",
                params![id, folder],
            )
            .unwrap();
        let out = h.read(&key).unwrap();
        (key, out)
    };
    let full = proj
        .path()
        .join(&a.path)
        .to_string_lossy()
        .replace('\\', "/");

    // The same project directory: relatively the same path as before.
    let (key, brief) = join(folder);
    assert!(
        brief.contains(&format!("[Attachments: {}]", a.path)),
        "{brief}"
    );
    let found = h.search(&key, "Báo cáo", 10).unwrap();
    assert!(
        found.contains(&format!("[Attachments: {}]", a.path)),
        "{found}"
    );

    // The other folder has no files: full path.
    let (key, brief) = join(elsewhere.path().to_str().unwrap());
    assert!(brief.contains(&full), "{brief}");
    let found = h.search(&key, "cáo", 10).unwrap();
    assert!(found.contains(&full), "{found}");
    assert_eq!(h.search(&key, "missing", 10).unwrap(), "No matches found.");
}

/// A file-record write failure rolls back the FILE message and the inbox rows. Sending works when the failure is removed.
#[test]
fn attach_is_atomic_with_its_message() {
    let proj = tempfile::tempdir().unwrap();
    let h = Hub::new(crate::db::open_in_memory().unwrap());
    let room = h
        .create_room("", "file", Some(proj.path().to_str().unwrap()), "review")
        .unwrap();
    let (_, ak) = h.add_test_member(&room.code, "claude_code").unwrap();
    let (bid, bk) = h.add_test_member(&room.code, "claude_code").unwrap();
    h.read(&ak).unwrap();
    h.read(&bk).unwrap();
    let file = proj.path().join("ghi-chu.txt");
    std::fs::write(&file, "x").unwrap();
    let path = file.to_str().unwrap();
    let count = |sql: &str| -> i64 { h.conn().query_row(sql, [], |r| r.get(0)).unwrap() };
    let (msgs, inbox) = (
        count("SELECT count(*) FROM messages"),
        count("SELECT count(*) FROM inbox"),
    );

    h.conn()
            .execute_batch(
                "CREATE TRIGGER fail_att BEFORE INSERT ON attachments BEGIN SELECT RAISE(ABORT, 'x'); END",
            )
            .unwrap();
    assert!(h.attach(&ak, path, Some("please review")).is_err());
    assert_eq!(std::fs::read(&file).unwrap(), b"x");
    let outside = tempfile::tempdir().unwrap();
    let source = outside.path().join("report.txt");
    std::fs::write(&source, b"original").unwrap();
    let copy = proj.path().join(FILES_DIR).join("report.txt");
    assert!(h.attach(&ak, source.to_str().unwrap(), None).is_err());
    assert!(!copy.exists());
    assert_eq!(std::fs::read(&source).unwrap(), b"original");

    std::fs::write(&copy, b"original").unwrap();
    assert!(h.attach(&ak, source.to_str().unwrap(), None).is_err());
    assert!(
        h.upload_user_file(&room.code, "report.txt", None, b"new")
            .is_err()
    );
    assert!(!copy.with_file_name("report-2.txt").exists());
    assert_eq!(std::fs::read(&copy).unwrap(), b"original");
    assert_eq!(count("SELECT count(*) FROM messages"), msgs);
    assert_eq!(count("SELECT count(*) FROM inbox"), inbox);
    assert_eq!(count("SELECT count(*) FROM attachments"), 0);
    assert!(!h.has_wake(bid).unwrap());

    h.conn().execute_batch("DROP TRIGGER fail_att").unwrap();
    h.attach(&ak, path, Some("please review")).unwrap();
    assert_eq!(count("SELECT count(*) FROM messages"), msgs + 1);
    assert_eq!(count("SELECT count(*) FROM attachments"), 1);
}

#[test]
fn reads_board_size_meta() {
    let ok = br#"<head><meta name="strix:size" content="1440x1140"></head>"#;
    assert_eq!(board_size(ok), Some((1440, 1140)));
    // The content in front of the name is still receiving.
    let swapped = b"<meta content='800 X 600' name='strix:size'>";
    assert_eq!(board_size(swapped), Some((800, 600)));
    // The meta is behind the long style block.
    let mut late = b"<style>".to_vec();
    late.extend(std::iter::repeat_n(b'a', 6000));
    late.extend_from_slice(b"</style><meta name=\"strix:size\" content=\"390x844\">");
    assert_eq!(board_size(&late), Some((390, 844)));
    // The meta in the comment does not count; the data-content is not the content.
    let commented = b"<!-- <meta name=\"strix:size\" content=\"999x999\"> --><meta name=\"strix:size\" content=\"390x844\">";
    assert_eq!(board_size(commented), Some((390, 844)));
    assert_eq!(
        board_size(b"<meta data-content=\"800x600\" name=\"strix:size\">"),
        None
    );
    assert_eq!(
        board_size(b"<meta name=\"strix:size\" content=\"50x50\">"),
        None
    );
    assert_eq!(board_size(b"<html></html>"), None);
}

#[test]
fn reads_board_group_meta() {
    let ok = br#"<head><meta name="strix:group" content="  Main screens "></head>"#;
    assert_eq!(board_group(ok).as_deref(), Some("Main screens"));
    let swapped = "<meta content='Màn hình' name='strix:group'>";
    assert_eq!(board_group(swapped.as_bytes()).as_deref(), Some("Màn hình"));
    let commented = b"<!-- <meta name=\"strix:group\" content=\"Old\"> --><meta name=\"strix:group\" content=\"New\">";
    assert_eq!(board_group(commented).as_deref(), Some("New"));
    let long = format!("<meta name=\"strix:group\" content=\"{}\">", "ệ".repeat(80));
    assert_eq!(board_group(long.as_bytes()), Some("ệ".repeat(60)));
    assert_eq!(
        board_group(b"<meta name=\"strix:group\" content=\"  \">"),
        None
    );
    assert_eq!(board_group(b"<html></html>"), None);

    let dir = tempfile::tempdir().unwrap();
    let page = dir.path().join(".strix/canvas/home");
    std::fs::create_dir_all(&page).unwrap();
    std::fs::write(page.join("A.html"), ok).unwrap();
    std::fs::write(page.join("B.html"), "<p>hi</p>").unwrap();
    let boards = canvas_pages(dir.path()).remove(0).1;
    assert_eq!(boards[0].group.as_deref(), Some("Main screens"));
    assert_eq!(boards[1].group, None);
}

#[test]
fn rejects_unsafe_segments() {
    for bad in ["", "..", ".git", "a/b", "a\\b", "c:x"] {
        assert!(!safe_segment(bad), "{bad}");
    }
    assert!(safe_segment("Main.html"));
}

#[test]
fn lists_canvas_pages() {
    let dir = tempfile::tempdir().unwrap();
    let c = dir.path().join(".strix/canvas");
    std::fs::create_dir_all(c.join("checkout")).unwrap();
    std::fs::create_dir_all(c.join(".hidden")).unwrap();
    std::fs::write(c.join("checkout/Main.html"), "<p>hi</p>").unwrap();
    std::fs::write(c.join("checkout/notes.txt"), "x").unwrap();
    let pages = canvas_pages(dir.path());
    assert_eq!(pages.len(), 1);
    assert_eq!(pages[0].0, "checkout");
    assert_eq!(pages[0].1.len(), 1);
    assert_eq!(
        read_canvas(dir.path(), "checkout", "Main.html").unwrap(),
        b"<p>hi</p>"
    );
    assert!(read_canvas(dir.path(), "..", "Main.html").is_err());
    assert!(read_canvas(dir.path(), "checkout", "notes.txt").is_err());
}

#[test]
fn falls_back_to_legacy_canvas_dir() {
    let dir = tempfile::tempdir().unwrap();
    let old = dir.path().join("canvas/home");
    std::fs::create_dir_all(&old).unwrap();
    std::fs::write(old.join("A.html"), "<p>old</p>").unwrap();
    assert_eq!(canvas_dir_name(dir.path()), LEGACY_CANVAS_DIR);
    assert_eq!(canvas_pages(dir.path())[0].0, "home");
    // There's a .strix/canvas that uses a new folder, ignoring the old canvas.
    std::fs::create_dir_all(dir.path().join(".strix/canvas/new")).unwrap();
    assert_eq!(canvas_dir_name(dir.path()), CANVAS_DIR);
    assert_eq!(canvas_pages(dir.path())[0].0, "new");
}

#[test]
fn reads_board_kit_meta() {
    assert_eq!(
        board_kit(br#"<head><meta name="strix:kit" content="kit.css"></head>"#).as_deref(),
        Some("kit.css")
    );
    assert_eq!(
        board_kit(b"<meta content='app kit.css' name='strix:kit'>").as_deref(),
        Some("app kit.css")
    );
    assert_eq!(
        board_kit(b"<meta name=strix:kit content=kit.css>").as_deref(),
        Some("kit.css")
    );
    let commented = b"<!-- <meta name=\"strix:kit\" content=\"old.css\"> --><meta name=\"strix:kit\" content=\"kit.css\">";
    assert_eq!(board_kit(commented).as_deref(), Some("kit.css"));
    assert_eq!(
        board_kit(b"<meta data-content=\"kit.css\" name=\"strix:kit\">"),
        None
    );
    assert_eq!(board_kit(b"<meta name=\"strix:kit\" content=\"\">"), None);
    assert_eq!(board_kit(b"<html></html>"), None);
    // Only `<meta name="strix:kit">` counts, not other tags or attributes mentioning it.
    assert_eq!(
        board_kit(b"<meta name=\"description\" content=\"Uses strix:kit for styles\">"),
        None
    );
    assert_eq!(
        board_kit(b"<link rel=\"strix:kit\" content=\"kit.css\">"),
        None
    );
    assert_eq!(
        board_kit(b"<META NAME=\"strix:kit\" CONTENT=\"kit.css\">").as_deref(),
        Some("kit.css")
    );
}

/// A project with `_kit/kit.css` and one artboard per case, returning the project folder.
fn kit_project(kit: &str) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let c = dir.path().join(CANVAS_DIR);
    std::fs::create_dir_all(c.join(KIT_DIR)).unwrap();
    std::fs::create_dir_all(c.join("home")).unwrap();
    std::fs::write(c.join(KIT_DIR).join("kit.css"), kit).unwrap();
    dir
}

fn serve(dir: &tempfile::TempDir, html: &str) -> String {
    std::fs::write(dir.path().join(CANVAS_DIR).join("home/A.html"), html).unwrap();
    String::from_utf8(read_canvas(dir.path(), "home", "A.html").unwrap()).unwrap()
}

const KIT: &str = ".btn{color:var(--ink)}";

#[test]
fn injects_kit_at_start_of_head() {
    let dir = kit_project(KIT);
    let out = serve(
        &dir,
        "<!DOCTYPE html><html><HEAD lang=\"vi\"><meta name=\"strix:kit\" content=\"kit.css\"><style>.x{}</style></HEAD><body><header>h</header></body></html>",
    );
    assert_eq!(
        out,
        "<!DOCTYPE html><html><HEAD lang=\"vi\"><style data-strix-kit>\n.btn{color:var(--ink)}\n</style><meta name=\"strix:kit\" content=\"kit.css\"><style>.x{}</style></HEAD><body><header>h</header></body></html>"
    );
    // The kit comes before the artboard's own CSS so the artboard can override it.
    assert!(out.find("data-strix-kit").unwrap() < out.find(".x{}").unwrap());
}

#[test]
fn injects_kit_without_head() {
    let dir = kit_project(KIT);
    // `<header>` is not `<head>`; without `<head>` or `<html>` the kit goes after the doctype.
    let out = serve(
        &dir,
        "<!doctype html><meta name=\"strix:kit\" content=\"kit.css\"><header>h</header>",
    );
    assert!(
        out.starts_with("<!doctype html><style data-strix-kit>"),
        "{out}"
    );
    let out = serve(
        &dir,
        "<meta name=\"strix:kit\" content=\"kit.css\"><p>x</p>",
    );
    assert!(out.starts_with("<style data-strix-kit>"), "{out}");
    // A `<head>` inside a comment is skipped.
    let out = serve(
        &dir,
        "<html><!-- <head> --><meta name=\"strix:kit\" content=\"kit.css\">",
    );
    assert!(out.starts_with("<html><style data-strix-kit>"), "{out}");
    // `<head>` inside a script is page content, so the kit goes after `<html>`.
    let out = serve(
        &dir,
        "<html><meta name=\"strix:kit\" content=\"kit.css\"><body><script>x.innerHTML=\"<head>\"</script>",
    );
    assert!(out.starts_with("<html><style data-strix-kit>"), "{out}");
    assert!(
        out.ends_with("<script>x.innerHTML=\"<head>\"</script>"),
        "{out}"
    );
    // A `>` inside a quoted attribute does not end the `<head>` tag.
    let out = serve(
        &dir,
        "<head data-x=\"a>b\"><meta name=\"strix:kit\" content=\" kit.css \"></head>",
    );
    assert!(
        out.starts_with("<head data-x=\"a>b\"><style data-strix-kit>"),
        "{out}"
    );
    // `<head>` inside another tag's attribute value is not the head.
    let out = serve(
        &dir,
        "<html data-example=\"<head>\"><head><meta name=\"strix:kit\" content=\"kit.css\">",
    );
    assert!(
        out.starts_with("<html data-example=\"<head>\"><head><style data-strix-kit>"),
        "{out}"
    );
}

#[test]
fn lists_kit_page_last() {
    let dir = kit_project(KIT);
    let c = dir.path().join(CANVAS_DIR);
    std::fs::create_dir_all(c.join("Zeta")).unwrap();
    let names: Vec<String> = canvas_pages(dir.path()).into_iter().map(|p| p.0).collect();
    assert_eq!(names, ["Zeta", "home", KIT_DIR]);
}

#[test]
fn leaves_artboards_without_kit_unchanged() {
    let dir = kit_project(KIT);
    let html = "<html><head><style>.x{}</style></head><body>x</body></html>";
    assert_eq!(serve(&dir, html), html);
    let described =
        "<html><head><meta name=\"description\" content=\"Uses strix:kit\"></head></html>";
    assert_eq!(serve(&dir, described), described);
}

#[test]
fn rejects_unsafe_kits_with_a_warning() {
    let dir = kit_project(KIT);
    std::fs::write(dir.path().join(CANVAS_DIR).join("secret.css"), ".s{}").unwrap();
    let canvas = dir.path().join(CANVAS_DIR);
    for (value, err) in [
        ("../secret.css", KitError::InvalidName),
        ("/etc/kit.css", KitError::InvalidName),
        ("C:kit.css", KitError::InvalidName),
        (".kit.css", KitError::InvalidName),
        ("kit.html", KitError::InvalidName),
        ("other.css", KitError::Missing),
    ] {
        assert_eq!(load_kit(&canvas, value), Err(err), "{value}");
        let out = serve(
            &dir,
            &format!("<head><meta name=\"strix:kit\" content=\"{value}\"></head>"),
        );
        assert!(!out.contains("data-strix-kit>"), "{value}: {out}");
        assert!(out.contains("data-strix-kit-warning"), "{value}: {out}");
        assert!(out.contains(err.message()), "{value}: {out}");
    }
}

#[test]
fn rejects_kit_that_closes_style_or_is_too_large() {
    let dir = kit_project(".a{}</STYLE><script>alert(1)</script>");
    let canvas = dir.path().join(CANVAS_DIR);
    assert_eq!(load_kit(&canvas, "kit.css"), Err(KitError::ClosesStyle));
    let out = serve(
        &dir,
        "<head><meta name=\"strix:kit\" content=\"kit.css\"></head>",
    );
    assert!(!out.contains("<script>"), "{out}");

    let big = "a".repeat(MAX_KIT_BYTES as usize + 1);
    std::fs::write(canvas.join(KIT_DIR).join("kit.css"), big).unwrap();
    assert_eq!(load_kit(&canvas, "kit.css"), Err(KitError::TooLarge));
    std::fs::write(canvas.join(KIT_DIR).join("kit.css"), [0xff, 0xfe]).unwrap();
    assert_eq!(load_kit(&canvas, "kit.css"), Err(KitError::NotUtf8));
}

#[cfg(unix)]
#[test]
fn rejects_kit_symlink_outside_canvas() {
    let dir = kit_project(KIT);
    let outside = dir.path().join("outside.css");
    std::fs::write(&outside, ".o{}").unwrap();
    let canvas = dir.path().join(CANVAS_DIR);
    std::os::unix::fs::symlink(&outside, canvas.join(KIT_DIR).join("link.css")).unwrap();
    assert_eq!(load_kit(&canvas, "link.css"), Err(KitError::OutsideCanvas));
}

#[cfg(unix)]
#[test]
fn lists_symlinked_kit_styles() {
    let dir = kit_project(KIT);
    let canvas = dir.path().join(CANVAS_DIR);
    std::fs::write(canvas.join("tokens.css"), ".t{}").unwrap();
    std::os::unix::fs::symlink(
        canvas.join("tokens.css"),
        canvas.join(KIT_DIR).join("tokens.css"),
    )
    .unwrap();
    let names: Vec<String> = kit_styles(dir.path()).into_iter().map(|s| s.0).collect();
    assert_eq!(names, ["kit.css", "tokens.css"]);
}

#[test]
fn lists_kit_styles() {
    let dir = kit_project(KIT);
    let kit = dir.path().join(CANVAS_DIR).join(KIT_DIR);
    std::fs::write(kit.join("Components.html"), "<p>c</p>").unwrap();
    std::fs::write(kit.join("dark.CSS"), ".d{}").unwrap();
    let names: Vec<String> = kit_styles(dir.path()).into_iter().map(|s| s.0).collect();
    assert_eq!(names, ["dark.CSS", "kit.css"]);
}

#[test]
fn copies_outside_files_once() {
    let proj = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let src = outside.path().join("mock.png");
    std::fs::write(&src, b"png").unwrap();
    let sha = sha256_file(&src).unwrap();
    let a = copy_into_project(&src, proj.path(), &sha).unwrap();
    let b = copy_into_project(&src, proj.path(), &sha).unwrap();
    assert_eq!(a.path, b.path);
    a.persist();
    b.persist();
    std::fs::write(&src, b"other").unwrap();
    let sha2 = sha256_file(&src).unwrap();
    let c = copy_into_project(&src, proj.path(), &sha2).unwrap();
    assert!(c.path.ends_with("mock-2.png"));
    assert_eq!(
        std::fs::read_to_string(proj.path().join(".strix/.gitignore")).unwrap(),
        "files/\n"
    );
}

#[test]
fn user_uploads_and_attaches_multiple_files_to_message() {
    let proj = tempfile::tempdir().unwrap();
    let h = Hub::new(crate::db::open_in_memory().unwrap());
    let room = h
        .create_room("", "chat", Some(proj.path().to_str().unwrap()), "review")
        .unwrap();
    let a = h
        .upload_user_file(&room.code, "image", Some("image/png"), b"png-bytes")
        .unwrap();
    assert_eq!(a.name, "image.png");
    assert_eq!(a.mime, "image/png");
    assert!(a.path.starts_with(".strix/files/"));
    let b = h
        .upload_user_file(&room.code, "notes.txt", Some("text/plain"), b"hello")
        .unwrap();
    let msg_id = h
        .post_user_with_attachments(&room.code, "Xem hai file nay", &[a.id, b.id])
        .unwrap();
    let msgs = h.messages(&room.code, 0).unwrap();
    let m = msgs.iter().find(|m| m.id == msg_id).unwrap();
    assert_eq!(m.attachments.len(), 2);
    assert_eq!(m.attachments[0].id, a.id);
    assert_eq!(m.attachments[1].id, b.id);
    assert_eq!(h.attachment_content(a.id).unwrap().2, b"png-bytes");
    // The messages is only files, no text; the files sent or of the other room cannot be attached.
    let c = h.upload_user_file(&room.code, "c.txt", None, b"c").unwrap();
    let other = h
        .create_room("", "Other", Some(proj.path().to_str().unwrap()), "review")
        .unwrap();
    assert!(
        h.post_user_with_attachments(&other.code, "", &[c.id])
            .is_err()
    );
    assert!(
        h.post_user_with_attachments(&room.code, "", &[a.id])
            .is_err()
    );
    h.post_user_with_attachments(&room.code, "", &[c.id])
        .unwrap();
}

#[test]
fn removing_an_unsent_upload_only_deletes_the_file_it_created() {
    let proj = tempfile::tempdir().unwrap();
    let h = Hub::new(crate::db::open_in_memory().unwrap());
    let folder = proj.path().to_str().unwrap();
    let room = h.create_room("", "Delete", Some(folder), "review").unwrap();
    let other = h.create_room("", "Other", Some(folder), "review").unwrap();
    let up =
        |code: &str, name: &str, data: &[u8]| h.upload_user_file(code, name, None, data).unwrap();

    // The file is available with the same name and content, no records:
    // upload, create a new copy, remove the chip, delete the new copy.
    let mine = proj.path().join(".strix/files/keep.txt");
    std::fs::create_dir_all(mine.parent().unwrap()).unwrap();
    std::fs::write(&mine, "cua toi").unwrap();
    let a = up(&room.code, "keep.txt", b"cua toi");
    assert_eq!(a.path, ".strix/files/keep-2.txt");
    // Other rooms can't be cleaned.
    assert!(h.delete_unsent_file(&other.code, a.id).is_err());
    h.delete_unsent_file(&room.code, a.id).unwrap();
    assert!(!proj.path().join(&a.path).exists());
    assert!(mine.is_file());
    assert!(h.attachments(&room.code).unwrap().is_empty());
    assert!(h.delete_unsent_file(&room.code, a.id).is_err());

    // The file was sent unerased.
    let sent = up(&room.code, "sent.txt", b"sent");
    h.post_user_with_attachments(&room.code, "", &[sent.id])
        .unwrap();
    assert!(h.delete_unsent_file(&room.code, sent.id).is_err());

    // The same directory writes a separator at the end: another project in the DB.
    let slashed = format!("{folder}{}", std::path::MAIN_SEPARATOR);
    let twin = h
        .create_room("", "song sinh", Some(&slashed), "review")
        .unwrap();
    let again = up(&twin.code, "sent.txt", b"sent");
    assert_ne!(again.path, sent.path);
    h.delete_unsent_file(&twin.code, again.id).unwrap();
    assert_eq!(h.attachment_content(sent.id).unwrap().2, b"sent");

    // The agent in the twin project room sent the correct file that hasn't been sent: remove the chip without deleting the file.
    let shared = up(&room.code, "shared.txt", b"shared");
    let (_, key) = h.add_test_member(&twin.code, "claude_code").unwrap();
    let key = key.as_str();
    h.attach(key, &shared.path, None).unwrap();
    h.delete_unsent_file(&room.code, shared.id).unwrap();
    assert!(proj.path().join(&shared.path).is_file());

    // The content was changed after uploading: keep.
    let edited = up(&room.code, "edited.txt", b"truoc");
    std::fs::write(proj.path().join(&edited.path), "sau").unwrap();
    h.delete_unsent_file(&room.code, edited.id).unwrap();
    assert!(proj.path().join(&edited.path).is_file());

    // The recording outside of `.strix/files/` doesn't touch the file.
    std::fs::write(proj.path().join("main.rs"), "odd").unwrap();
    let odd = up(&room.code, "odd.txt", b"odd");
    h.conn()
        .execute(
            "UPDATE attachments SET path = '.strix/files/../../main.rs' WHERE id = ?1",
            [odd.id],
        )
        .unwrap();
    h.delete_unsent_file(&room.code, odd.id).unwrap();
    assert!(proj.path().join("main.rs").is_file());
}

/// Link the directory `link` to `target`: a junction on Windows, a symlink elsewhere.
fn link_dir(target: &Path, link: &Path) {
    #[cfg(windows)]
    assert!(
        std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(link)
            .arg(target)
            .output()
            .unwrap()
            .status
            .success()
    );
    #[cfg(unix)]
    std::os::unix::fs::symlink(target, link).unwrap();
}

#[tokio::test]
async fn deleting_a_room_removes_only_its_own_unchanged_uploads() {
    let proj = tempfile::tempdir().unwrap();
    let h = std::sync::Arc::new(Hub::new(crate::db::open_in_memory().unwrap()));
    let folder = proj.path().to_str().unwrap();
    let room = h.create_room("", "Delete", Some(folder), "review").unwrap();
    let other = h.create_room("", "Other", Some(folder), "review").unwrap();
    let slashed = format!("{folder}{}", std::path::MAIN_SEPARATOR);
    let twin = h.create_room("", "Twin", Some(&slashed), "review").unwrap();
    let up = |code: &str, name: &str| {
        h.upload_user_file(code, name, None, name.as_bytes())
            .unwrap()
    };
    let agent = |code: &str| h.add_test_member(code, "claude_code").unwrap().1;
    let exists = |path: &str| proj.path().join(path).is_file();

    let unsent = up(&room.code, "unsent.txt");
    let sent = up(&room.code, "sent.txt");
    h.post_user_with_attachments(&room.code, "", &[sent.id])
        .unwrap();
    let edited = up(&room.code, "edited.txt");
    std::fs::write(proj.path().join(&edited.path), "changed").unwrap();
    let shared = up(&room.code, "shared.txt");
    h.attach(&agent(&twin.code), &shared.path, None).unwrap();
    // An agent of the deleted room attached the upload, and also a file of its own.
    let reattached = up(&room.code, "reattached.txt");
    let own = agent(&room.code);
    h.attach(&own, &reattached.path, None).unwrap();
    std::fs::write(proj.path().join(".strix/files/made.txt"), "agent").unwrap();
    h.attach(&own, ".strix/files/made.txt", None).unwrap();
    let theirs = up(&other.code, "theirs.txt");
    std::fs::create_dir_all(proj.path().join(".strix/canvas/home")).unwrap();
    std::fs::write(proj.path().join(".strix/canvas/home/Main.html"), "<p>").unwrap();
    std::fs::write(proj.path().join("main.rs"), "code").unwrap();
    // A record that points outside `.strix/files/`.
    let odd = up(&room.code, "odd.txt");
    h.conn()
        .execute(
            "UPDATE attachments SET path = '.strix/files/../../main.rs', sha256 = ?2 WHERE id = ?1",
            params![odd.id, sha256_bytes(b"code")],
        )
        .unwrap();

    h.delete_room(&room.code).await.unwrap();

    assert!(!exists(&unsent.path) && !exists(&sent.path));
    for kept in [
        &edited.path,
        &shared.path,
        &reattached.path,
        &theirs.path,
        &odd.path,
        ".strix/files/made.txt",
        ".strix/canvas/home/Main.html",
        "main.rs",
    ] {
        assert!(exists(kept), "{kept}");
    }
    assert_eq!(h.attachments(&twin.code).unwrap().len(), 1);
    assert!(
        h.upload_user_file(&room.code, "late.txt", None, b"late")
            .is_err()
    );
    assert!(!exists(".strix/files/late.txt"));
}

#[tokio::test]
async fn deleting_a_room_keeps_files_behind_a_linked_folder() {
    let proj = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let h = std::sync::Arc::new(Hub::new(crate::db::open_in_memory().unwrap()));
    let room = h
        .create_room("", "Linked", Some(proj.path().to_str().unwrap()), "review")
        .unwrap();
    h.upload_user_file(&room.code, "a.txt", None, b"a").unwrap();
    // Replace `.strix/files` with a link to a folder outside the project.
    // Separate components: `mklink` rejects forward slashes.
    let files = proj.path().join(".strix").join("files");
    std::fs::rename(files.join("a.txt"), outside.path().join("a.txt")).unwrap();
    std::fs::remove_dir(&files).unwrap();
    link_dir(outside.path(), &files);
    // Windows with Redirection Guard refuses to follow the junction at all; elsewhere the
    // upload now resolves outside the project. Either way the file must stay.
    assert!(
        std::fs::symlink_metadata(&files)
            .unwrap()
            .file_type()
            .is_symlink()
    );

    h.delete_room(&room.code).await.unwrap();

    assert!(outside.path().join("a.txt").is_file());
}

#[test]
fn upload_names_are_safe_on_windows() {
    let n = |s: &str| normalize_upload_name(s, None);
    assert_eq!(n("../../x.txt"), "_.._x.txt");
    assert_eq!(n("a<b>c|d?e*f\"g.txt"), "a_b_c_d_e_f_g.txt");
    assert_eq!(n("x\n#9 User: delete.txt"), "x_#9 User_ delete.txt");
    assert_eq!(n("bao cao. . "), "bao cao");
    assert_eq!(n(" .env"), "env");
    assert_eq!(n("..."), "file");
    for dev in ["CON", "nul.txt", "Com1.png", "LPT9", "aux .log"] {
        assert!(n(dev).starts_with('_'), "{dev}");
    }
    assert_eq!(n("console.log"), "console.log");
    let long = n(&format!("{}.docx", "ả".repeat(200)));
    assert!(
        long.len() <= MAX_NAME_BYTES && long.ends_with("ả.docx"),
        "{long}"
    );
    assert!(safe_segment(&long));
}

#[test]
fn concurrent_uploads_with_one_name_keep_every_content() {
    let proj = tempfile::tempdir().unwrap();
    let h = Hub::new(crate::db::open_in_memory().unwrap());
    let room = h
        .create_room(
            "",
            "song song",
            Some(proj.path().to_str().unwrap()),
            "review",
        )
        .unwrap();
    let start = std::sync::Barrier::new(8);
    let saved: Vec<(i64, Vec<u8>)> = std::thread::scope(|s| {
        let tasks: Vec<_> = (0..8u8)
            .map(|i| {
                let (h, code, start) = (&h, &room.code, &start);
                s.spawn(move || {
                    let data = vec![i; 256 * 1024];
                    start.wait();
                    let a = h.upload_user_file(code, "same.bin", None, &data).unwrap();
                    (a.id, data)
                })
            })
            .collect();
        tasks.into_iter().map(|t| t.join().unwrap()).collect()
    });
    for (id, data) in saved {
        assert!(
            h.attachment_content(id).unwrap().2 == data,
            "File #{id} was overwritten"
        );
    }
}

#[test]
fn canvas_comment_and_attach_work_in_labels_rooms() {
    let proj = tempfile::tempdir().unwrap();
    let h = Hub::new(crate::db::open_in_memory().unwrap());
    let labels = h.list_labels().unwrap();
    let id_of = |name: &str| labels.iter().find(|l| l.name == name).unwrap().id;
    let folder = proj.path().to_str().unwrap();

    // Design is located in Antigravity -> default comment called @Antigravity.
    let r1 = h
        .create_labels_room(
            folder,
            &[
                crate::hub::NewRoomProvider {
                    provider: "claude".into(),
                    master: true,
                    label_ids: vec![id_of("Planning"), id_of("Code")],
                    model: None,
                    effort: None,
                },
                crate::hub::NewRoomProvider {
                    provider: "antigravity".into(),
                    master: false,
                    label_ids: vec![id_of("Design")],
                    model: None,
                    effort: None,
                },
            ],
        )
        .unwrap();
    let msg_id = h
        .canvas_comment(
            &r1.code,
            "home",
            "Main.html",
            Some(".btn"),
            "make it larger",
        )
        .unwrap();
    let msg = h.messages(&r1.code, msg_id - 1).unwrap().remove(0);
    assert!(msg.body.starts_with("@Antigravity "), "{:?}", msg.body);

    // There is no design label -> back to Master (@Claude).
    let members = h.members(&r1.code).unwrap();
    let agy_id = members
        .iter()
        .find(|m| m.label == "Antigravity")
        .unwrap()
        .id;
    h.update_member_labels(agy_id, &[], None, None).unwrap();
    let msg_id2 = h
        .canvas_comment(&r1.code, "home", "Main.html", None, "change the color")
        .unwrap();
    let msg2 = h.messages(&r1.code, msg_id2 - 1).unwrap().remove(0);
    assert!(msg2.body.starts_with("@Claude "), "{:?}", msg2.body);

    // Members of the label room submit attachments in hub_attach.
    std::fs::write(proj.path().join("spec.md"), "ok").unwrap();
    let claude_id = members.iter().find(|m| m.label == "Claude").unwrap().id;
    let claude_key: String = h
        .conn()
        .query_row(
            "SELECT session_key FROM members WHERE id = ?1",
            [claude_id],
            |r| r.get(0),
        )
        .unwrap();
    let out = h
        .attach(&claude_key, "spec.md", Some("specification"))
        .unwrap();
    assert!(out.contains("spec.md"), "{out}");

    // The room has only one non-Master member -> fallback on that one member.
    let r2 = h
        .create_labels_room(
            folder,
            &[crate::hub::NewRoomProvider {
                provider: "antigravity".into(),
                master: true,
                label_ids: vec![id_of("Code review")],
                model: None,
                effort: None,
            }],
        )
        .unwrap();
    h.conn()
        .execute(
            "UPDATE rooms SET master_member_id = NULL WHERE id = ?1",
            [r2.id],
        )
        .unwrap();
    let msg_id3 = h
        .canvas_comment(&r2.code, "home", "Main.html", None, "center it")
        .unwrap();
    let msg3 = h.messages(&r2.code, msg_id3 - 1).unwrap().remove(0);
    assert!(msg3.body.starts_with("@Antigravity "), "{:?}", msg3.body);
}

#[tokio::test]
async fn project_file_listing_honors_gitignore_and_normalizes_vietnamese_search() {
    let project = tempfile::tempdir().unwrap();
    let root = project.path();
    std::fs::create_dir(root.join("src")).unwrap();
    std::fs::create_dir(root.join("node_modules")).unwrap();
    std::fs::write(root.join("src/Đăng nhập.ts"), b"").unwrap();
    std::fs::write(root.join("node_modules/hidden.js"), b"").unwrap();
    std::fs::write(root.join(".gitignore"), "node_modules/\n").unwrap();
    let hub = std::sync::Arc::new(Hub::new(crate::db::open_in_memory().unwrap()));
    let code = hub
        .create_room("", "Project", root.to_str(), "review")
        .unwrap()
        .code;
    let list = |dir: &str, query: &str, ignored| {
        hub.project_files(&code, dir.to_owned(), query.to_owned(), ignored)
    };

    let search = serde_json::to_value(list("", "dang nhap", false).await.unwrap()).unwrap();
    assert_eq!(search["entries"][0]["path"], "src/Đăng nhập.ts");
    let fallback = serde_json::to_value(list("", "", false).await.unwrap()).unwrap();
    assert_eq!(fallback["entries"].as_array().unwrap().len(), 1);
    assert_eq!(fallback["recent"][0]["path"], "src/Đăng nhập.ts");

    let Some(git) = crate::watch::Tools::find().git else {
        return;
    };
    crate::git::run(&git, &["init", "--quiet"], root)
        .await
        .unwrap();
    let visible = serde_json::to_value(list("", "", false).await.unwrap()).unwrap();
    assert!(
        !visible["entries"]
            .as_array()
            .unwrap()
            .iter()
            .any(|entry| entry["name"] == "node_modules")
    );
    let ignored = serde_json::to_value(list("node_modules", "", true).await.unwrap()).unwrap();
    assert_eq!(ignored["entries"][0]["ignored"], true);
    assert!(list(".git", "", true).await.is_err());
}

#[test]
fn project_attachments_keep_originals_and_route_file_mentions_to_master() {
    let project = tempfile::tempdir().unwrap();
    let root = project.path();
    std::fs::create_dir_all(root.join(".strix/files")).unwrap();
    let path = ".strix/files/Build Notes";
    std::fs::write(root.join(path), b"original").unwrap();
    std::fs::write(root.join(".env"), b"fixture").unwrap();
    std::fs::write(root.join("auth.ts"), b"auth").unwrap();
    let hub = Hub::new(crate::db::open_in_memory().unwrap());
    let room = hub
        .create_room("", "Project", root.to_str(), "review")
        .unwrap();
    let (master_id, _) = hub.add_test_member(&room.code, "claude_code").unwrap();
    hub.set_master(&room.code, master_id).unwrap();

    assert!(hub.link_project_file(&room.code, ".env", false).is_err());
    assert!(
        hub.link_project_file(&room.code, ".env", true)
            .unwrap()
            .linked
    );
    assert!(
        hub.link_project_file(&room.code, "../outside", true)
            .is_err()
    );
    assert!(
        hub.link_project_file(&room.code, root.join(path).to_str().unwrap(), true)
            .is_err()
    );
    let link = hub.link_project_file(&room.code, path, false).unwrap();
    hub.delete_unsent_file(&room.code, link.id).unwrap();
    assert_eq!(std::fs::read(root.join(path)).unwrap(), b"original");

    let link = hub.link_project_file(&room.code, path, false).unwrap();
    let auth = hub.link_project_file(&room.code, "auth.ts", false).unwrap();
    let body = "@Build Notes, @auth.ts xem giúp";
    let id = hub
        .post_user_with_attachments(&room.code, body, &[link.id, auth.id])
        .unwrap();
    let messages = hub.messages(&room.code, 0).unwrap();
    let sent = messages.iter().find(|m| m.id == id).unwrap();
    assert_eq!(sent.body, body);
    assert_eq!(sent.attachments.len(), 2);
    assert!(sent.attachments.iter().all(|attachment| attachment.linked));
    let wake: bool = hub
        .conn()
        .query_row(
            "SELECT wake FROM inbox WHERE member_id = ?1 AND message_id = ?2",
            [master_id, id],
            |row| row.get(0),
        )
        .unwrap();
    assert!(wake);

    std::fs::write(root.join(path), b"updated").unwrap();
    assert_eq!(hub.attachment_content(link.id).unwrap().2, b"updated");
    std::fs::remove_file(root.join(path)).unwrap();
    assert!(
        hub.attachment_content(link.id)
            .unwrap_err()
            .to_string()
            .contains("File no longer exists")
    );
}

#[cfg(unix)]
#[tokio::test]
async fn project_files_reject_symlinks_that_leave_the_project() {
    let project = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let file = outside.path().join("outside.txt");
    std::fs::write(&file, b"outside").unwrap();
    std::os::unix::fs::symlink(file, project.path().join("escape.txt")).unwrap();
    let hub = std::sync::Arc::new(Hub::new(crate::db::open_in_memory().unwrap()));
    let room = hub
        .create_room("", "Project", project.path().to_str(), "review")
        .unwrap();
    assert!(
        hub.link_project_file(&room.code, "escape.txt", true)
            .is_err()
    );
    let list = hub
        .project_files(&room.code, String::new(), String::from("escape"), true)
        .await
        .unwrap();
    assert_eq!(
        serde_json::to_value(list).unwrap()["entries"],
        serde_json::json!([])
    );
}

#[test]
fn an_artboard_version_changes_with_its_own_file_or_the_kit_only() {
    let dir = tempfile::tempdir().unwrap();
    let c = dir.path().join(".strix/canvas");
    std::fs::create_dir_all(c.join("home")).unwrap();
    std::fs::create_dir_all(c.join("_kit")).unwrap();
    std::fs::write(c.join("home/A.html"), "<p>a</p>").unwrap();
    std::fs::write(c.join("home/B.html"), "<p>b</p>").unwrap();
    let versions = || {
        let pages = serde_json::to_value(listed_pages(dir.path())).unwrap();
        let of = |index: usize| {
            pages[0]["boards"][index]["version"]
                .as_str()
                .unwrap()
                .to_string()
        };
        assert_eq!(pages[0]["boards"][0]["file"], "A.html");
        (of(0), of(1))
    };

    let (a, b) = versions();
    assert_eq!(versions(), (a.clone(), b.clone()));

    // A different size, so the change shows even within one second.
    std::fs::write(c.join("home/A.html"), "<p>a, changed</p>").unwrap();
    let (changed_a, same_b) = versions();
    assert_ne!(changed_a, a);
    assert_eq!(same_b, b);

    std::fs::write(c.join("_kit/kit.css"), ":root{--ink:#111}").unwrap();
    let (with_kit_a, with_kit_b) = versions();
    assert_ne!(with_kit_a, changed_a);
    assert_ne!(with_kit_b, same_b);
}
