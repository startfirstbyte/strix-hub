use std::path::PathBuf;
use std::time::Duration;

use rmcp::{
    ServiceExt,
    model::{CallToolRequest, CallToolRequestParams, ClientConfig, ClientRequest},
    service::PeerRequestOptions,
    transport::{
        StreamableHttpClientTransport, streamable_http_client::StreamableHttpClientTransportConfig,
    },
};
use tokio_util::sync::CancellationToken;

use super::*;
use crate::agents::Provider;
use crate::permissions::{PermissionRequestView, RoomPermissionMode};
use crate::skills::SkillDocumentInput;

const TEXT: &str = "echo one\necho two\n";

/// A room whose writer has an active Auto turn, and a skill with a document that is on.
struct Session {
    hub: Arc<Hub>,
    directory: tempfile::TempDir,
    room: String,
    id: i64,
    key: String,
    skill_id: i64,
}

impl Session {
    fn new() -> Self {
        let directory = tempfile::tempdir().unwrap();
        let hub = Arc::new(Hub::new(crate::db::open_in_memory().unwrap()));
        let room = hub
            .create_room("", "Work", directory.path().to_str(), "review")
            .unwrap()
            .code;
        let draft = SkillDraft {
            name: "Release".into(),
            description: "When releasing".into(),
            instructions: "Run the script.".into(),
            documents: vec![SkillDocumentInput {
                name: "guide.md".into(),
                content: "Guide".into(),
            }],
            scripts: Vec::new(),
        };
        let SaveOutcome::Saved { skill } = hub.create_skill(&draft).unwrap() else {
            panic!("skill not saved");
        };
        let skill_id = skill.summary.id;
        hub.set_skill_enabled(skill_id, true).unwrap();
        let id = hub
            .launch_test_agent(&room, Provider::Claude, &["Code"])
            .unwrap();
        hub.conn()
            .execute("UPDATE rooms SET permission_mode='auto'", [])
            .unwrap();
        let key = hub
            .conn()
            .query_row("SELECT session_key FROM members WHERE id=?1", [id], |row| {
                row.get(0)
            })
            .unwrap();
        for tokens in [&hub.agent_runs, &hub.turn_exits] {
            tokens.lock().unwrap().insert(id, CancellationToken::new());
        }
        let mut turn = hub.turn_start(id).unwrap();
        turn.woken_by_user = true;
        hub.begin_task_turn(id, &turn).unwrap();
        let session = Self {
            hub,
            directory,
            room,
            id,
            key,
            skill_id,
        };
        session.set_mode(Some(RoomPermissionMode::Auto));
        session.write("check.sh", TEXT);
        session
    }

    fn set_mode(&self, mode: Option<RoomPermissionMode>) {
        self.hub
            .active_turns
            .lock()
            .unwrap()
            .get_mut(&self.id)
            .unwrap()
            .permission_mode = mode;
    }

    fn write(&self, name: &str, content: &str) -> PathBuf {
        let path = self.directory.path().join(name);
        std::fs::write(&path, content).unwrap();
        path
    }

    fn cards(&self) -> Vec<PermissionRequestView> {
        self.hub.permission_requests(&self.room).unwrap()
    }

    async fn add(&self, path: &str) -> Result<String> {
        tokio::time::timeout(
            Duration::from_secs(20),
            self.hub.add_skill_script(&self.key, self.skill_id, path),
        )
        .await
        .expect("the request did not finish")
    }

    /// Ask to add `path` and let `answer` act on the waiting card.
    async fn add_answering(
        &self,
        path: &str,
        answer: impl FnOnce(&PermissionRequestView),
    ) -> Result<String> {
        let act = async {
            let card = tokio::time::timeout(Duration::from_secs(5), async {
                loop {
                    if let Some(card) = self.cards().into_iter().find(|card| card.in_turn) {
                        return card;
                    }
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
            })
            .await
            .expect("approval card");
            answer(&card);
        };
        let (result, ()) = tokio::join!(self.add(path), act);
        result
    }

    fn decide(&self, card: &PermissionRequestView, decision: &str) {
        self.hub
            .decide_permission(card.id, decision, None, None)
            .unwrap();
    }

    fn allow(&self) -> impl FnOnce(&PermissionRequestView) {
        |card| self.decide(card, "once")
    }

    fn skill(&self) -> SkillDetail {
        self.hub.skill(self.skill_id).unwrap()
    }

    /// Take write access from the turn. A read-only turn cannot answer a card, so allow it first.
    fn drop_write_access(&self) {
        self.hub
            .active_turns
            .lock()
            .unwrap()
            .get_mut(&self.id)
            .unwrap()
            .access = Some(crate::agents::TurnAccess::Read);
    }

    /// The room events that say an allowed script was not saved.
    fn unsaved_events(&self) -> Vec<String> {
        let conn = self.hub.conn();
        let mut statement = conn
            .prepare("SELECT body FROM messages WHERE kind='event' AND body LIKE '%could not save script%' ORDER BY id")
            .unwrap();
        statement
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap()
    }

    /// The names and texts of the scripts in the current revision.
    fn scripts(&self) -> Vec<(String, String)> {
        let revision_id = self.skill().summary.revision_id;
        scripts::list_with_content(&self.hub.conn(), revision_id)
            .unwrap()
            .into_iter()
            .map(|s| (s.meta.name, s.content))
            .collect()
    }

    /// The add is refused with `expected` before any card opens, and nothing is saved.
    async fn assert_refused(&self, path: &str, expected: &str) {
        let (cards, revision) = (self.cards().len(), self.skill().summary.revision);
        let error = self.add(path).await.unwrap_err().to_string();
        assert!(error.contains(expected), "{path}: {error}");
        assert_eq!(self.cards().len(), cards, "{path}");
        assert_eq!(self.skill().summary.revision, revision, "{path}");
    }
}

fn script(name: &str, content: &str) -> (String, String) {
    (name.into(), content.into())
}

#[tokio::test]
async fn an_allowed_script_is_saved_as_a_new_revision_with_everything_else_kept() {
    // Every permission mode asks, and so does a room with legacy settings.
    for mode in [
        Some(RoomPermissionMode::Auto),
        Some(RoomPermissionMode::FullAccess),
        None,
    ] {
        let s = Session::new();
        s.set_mode(mode);
        let result = s
            .add_answering(" check.sh ", |card| {
                assert_eq!(card.tool_name, SKILL_SCRIPT_ADD_TOOL);
                assert!(!card.script_trust && !card.dangerous, "{mode:?}");
                assert!(
                    card.command.starts_with(&format!(
                        "Add script check.sh in skill #{} Release\nRevision 1, skill is on. Read from check.sh in the project.\nScript check.sh (sh), 1 KB, SHA-256 {}\n",
                        s.skill_id,
                        crate::files::sha256_bytes(TEXT.as_bytes())
                    )),
                    "{}",
                    card.command
                );
                assert!(card.command.ends_with(&format!("\n\n{TEXT}")));
                assert!(s.scripts().is_empty(), "saved before approval");
                s.decide(card, "once");
            })
            .await
            .unwrap();
        assert!(result.contains("as revision 2"), "{result}");
        assert_eq!(s.scripts(), [script("check.sh", TEXT)]);
        let skill = s.skill();
        assert_eq!(skill.instructions, "Run the script.");
        assert_eq!(skill.documents[0].name, "guide.md");
        assert!(skill.summary.enabled);
        let event: String = s
            .hub
            .conn()
            .query_row(
                "SELECT body FROM messages WHERE kind='event' ORDER BY id DESC LIMIT 1",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert!(
            event.contains(&format!(
                " added script check.sh in skill #{} Release (revision 2, SHA-256 ",
                s.skill_id
            )),
            "{event}"
        );
    }
}

#[tokio::test]
async fn the_card_cannot_be_always_allowed_and_a_denial_saves_nothing() {
    let s = Session::new();
    let error = s
        .add_answering("check.sh", |card| {
            assert!(
                s.hub
                    .decide_permission(card.id, "always", None, None)
                    .is_err()
            );
            s.decide(card, "deny");
        })
        .await
        .unwrap_err();
    assert!(error.to_string().contains("declined"), "{error}");
    assert_eq!(s.skill().summary.revision, 1);

    // The next request asks again.
    s.add_answering("check.sh", s.allow()).await.unwrap();
    assert_eq!(s.skill().summary.revision, 2);
}

#[tokio::test]
async fn the_text_on_the_card_is_saved_when_the_file_changes_while_it_waits() {
    let s = Session::new();
    s.add_answering("check.sh", |card| {
        s.write("check.sh", "echo swapped\n");
        s.decide(card, "once");
    })
    .await
    .unwrap();
    assert_eq!(s.scripts(), [script("check.sh", TEXT)]);
}

#[tokio::test]
async fn replacing_a_script_shows_the_change_and_removes_its_trust() {
    let s = Session::new();
    s.add_answering("check.sh", s.allow()).await.unwrap();
    s.write("other.py", "print(1)\n");
    s.add_answering("other.py", s.allow()).await.unwrap();
    s.hub
        .conn()
        .execute(
            "INSERT INTO skill_script_trusts(project_id, skill_id, script_name, sha256)
             SELECT rm.project_id, s.id, f.name, f.sha256
             FROM rooms rm, skills s JOIN skill_revision_files f ON f.revision_id = s.current_revision_id
             WHERE f.name = 'check.sh'",
            [],
        )
        .unwrap();
    s.assert_refused("check.sh", "already has this exact script")
        .await;

    let changed = "echo one\necho three\n";
    s.write("check.sh", changed);
    s.add_answering("check.sh", |card| {
        assert!(card.command.starts_with("Replace script check.sh in skill #"));
        assert!(
            card.command.ends_with(&format!(
                "\n\nChanged part, from line 2 (- current, + new):\n- echo two\n+ echo three\n\nWhole new script:\n{changed}"
            )),
            "{}",
            card.command
        );
        s.decide(card, "once");
    })
    .await
    .unwrap();
    assert_eq!(
        s.scripts(),
        [
            script("check.sh", changed),
            script("other.py", "print(1)\n")
        ]
    );
    assert!(s.hub.skill_script_trusts(s.skill_id).unwrap().is_empty());
}

#[tokio::test]
async fn a_change_that_does_not_fit_or_removes_a_risky_line_is_left_out_of_the_card() {
    let long = |letter: &str| format!("# {}\n", letter.repeat(12_000));
    let risky = "echo a; rm -rf build\n".to_owned();
    for (old, new) in [(long("a"), long("b")), (risky, "echo a\n".to_owned())] {
        let s = Session::new();
        let edit = SkillEdit {
            base_revision_id: s.skill().summary.revision_id,
            draft: draft_with(
                &s.skill(),
                Vec::new(),
                Vec::new(),
                SkillScriptInput {
                    name: "check.sh".into(),
                    content: old,
                },
            ),
        };
        s.hub.edit_skill(s.skill_id, &edit).unwrap();
        s.write("check.sh", &new);
        s.add_answering("check.sh", |card| {
            assert!(!card.dangerous);
            assert!(card.command.contains("is not shown. Compare it in Skills."));
            assert!(card.command.ends_with(&new));
            s.decide(card, "once");
        })
        .await
        .unwrap();
        assert_eq!(s.scripts(), [script("check.sh", &new)]);
    }
}

#[tokio::test]
async fn an_edit_an_archive_or_a_stop_while_the_card_waits_saves_nothing() {
    let s = Session::new();
    let error = s
        .add_answering("check.sh", |card| {
            let current = s.skill();
            let edit = SkillEdit {
                base_revision_id: current.summary.revision_id,
                draft: SkillDraft {
                    name: "Release".into(),
                    description: "When releasing".into(),
                    instructions: "Changed by the user.".into(),
                    documents: Vec::new(),
                    scripts: Vec::new(),
                },
            };
            s.hub.edit_skill(s.skill_id, &edit).unwrap();
            s.decide(card, "once");
        })
        .await
        .unwrap_err();
    assert!(error.to_string().contains("changed while the card waited"));
    assert_eq!(s.skill().summary.revision, 2);
    assert!(s.scripts().is_empty());
    let unsaved = format!(
        " could not save script check.sh in skill #{} Release, although it was allowed. Nothing was saved.",
        s.skill_id
    );
    let events = s.unsaved_events();
    assert_eq!(events.len(), 1, "{events:?}");
    assert!(events[0].ends_with(&unsaved), "{events:?}");

    let error = s
        .add_answering("check.sh", |card| {
            s.decide(card, "once");
            s.drop_write_access();
        })
        .await
        .unwrap_err();
    assert!(error.to_string().contains("write access"), "{error}");
    assert_eq!(s.unsaved_events().len(), 2);
    s.hub
        .active_turns
        .lock()
        .unwrap()
        .get_mut(&s.id)
        .unwrap()
        .access = None;

    let error = s
        .add_answering("check.sh", |card| {
            s.hub.archive_skill(s.skill_id).unwrap();
            s.decide(card, "once");
        })
        .await
        .unwrap_err();
    assert_eq!(error.to_string(), RESTORE_TO_EDIT);
    let events = s.unsaved_events();
    assert_eq!(events.len(), 3, "{events:?}");
    assert!(events[2].ends_with(&unsaved), "{events:?}");

    // Stopping the turn closes the card.
    let s = Session::new();
    let result = s
        .add_answering("check.sh", |_| {
            s.hub.turn_exits.lock().unwrap()[&s.id].cancel()
        })
        .await;
    assert!(result.is_err());
    assert!(s.cards().iter().all(|card| card.status == "expired"));
    assert!(s.scripts().is_empty());
    assert!(s.unsaved_events().is_empty());
}

#[tokio::test]
async fn refusals_saves_and_failed_events_are_logged_without_script_text() {
    crate::keep_debug_callsites_enabled();
    let log = tempfile::NamedTempFile::new().unwrap();
    let subscriber = tracing_subscriber::fmt()
        .with_ansi(false)
        .with_max_level(tracing::Level::DEBUG)
        .with_writer(log.reopen().unwrap())
        .finish();
    let _guard = tracing::subscriber::set_default(subscriber);

    let s = Session::new();
    s.write("risky.sh", "rm -rf build\n");
    s.assert_refused("risky.sh", "risky command").await;
    s.add_answering("check.sh", s.allow()).await.unwrap();
    // The next save loses write access, and the room cannot take the event that says so.
    s.write("next.sh", "echo next\n");
    let error = s
        .add_answering("next.sh", |card| {
            s.hub
                .conn()
                .execute_batch(
                    "CREATE TRIGGER no_events BEFORE INSERT ON messages WHEN NEW.kind = 'event'
                     BEGIN SELECT RAISE(ABORT, 'events are off'); END",
                )
                .unwrap();
            s.decide(card, "once");
            s.drop_write_access();
        })
        .await
        .unwrap_err();
    assert!(error.to_string().contains("write access"), "{error}");

    let room_id: i64 = s
        .hub
        .conn()
        .query_row("SELECT room_id FROM members WHERE id=?1", [s.id], |row| {
            row.get(0)
        })
        .unwrap();
    let log = std::fs::read_to_string(log.path()).unwrap();
    let member = format!("member={}", s.id);
    let room = format!("room={room_id}");
    // The lost write access is logged as a denial too, so the refused script needs its source.
    for (message, fields) in [
        (
            "Permission denied",
            ["tool=\"SkillScriptAdd\"", "source=\"not_reviewable\""],
        ),
        (
            "Skill script saved for an agent",
            ["revision=2", "replaced=false"],
        ),
        (
            "Could not post the unsaved skill script",
            ["skill=", "events are off"],
        ),
    ] {
        assert!(
            log.lines().any(|line| line.contains(message)
                && fields.iter().all(|field| line.contains(field))
                && line.contains(&member)
                && line.contains(&room)),
            "{message}: {log}"
        );
    }
    for private in ["check.sh", "risky.sh", "next.sh", "echo ", "rm -rf"] {
        assert!(!log.contains(private), "{private}: {log}");
    }
}

#[tokio::test]
async fn refused_scripts_never_reach_the_user() {
    let s = Session::new();
    s.write("notes.md", "text");
    s.write("hidden.sh", "echo \u{202e}hi\n");
    s.write("risky.sh", "rm -rf build\n");
    s.write("big.sh", &"#".repeat(scripts::SCRIPT_MAX_BYTES + 1));
    s.write(".env", "KEY=1");
    s.write("two\u{200b}.sh", "echo hi\n");
    for (path, expected) in [
        ("notes.md", "is not supported"),
        ("hidden.sh", "hidden character"),
        ("two\u{200b}.sh", "hidden character"),
        ("risky.sh", "risky command"),
        ("big.sh", "Each script must be 16 KB or smaller"),
        (".env", "may hold secrets"),
        ("missing.sh", "no longer exists"),
        ("../escape.sh", "relative path"),
        ("", "relative path"),
    ] {
        s.assert_refused(path, expected).await;
    }
    s.hub.archive_skill(s.skill_id).unwrap();
    s.assert_refused("check.sh", RESTORE_TO_EDIT).await;
    let missing = s.hub.add_skill_script(&s.key, 999, "check.sh").await;
    assert_eq!(
        missing.unwrap_err().to_string(),
        "Skill #999 does not exist"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn a_symlink_that_leaves_the_project_is_refused() {
    let s = Session::new();
    let outside = tempfile::tempdir().unwrap();
    std::fs::write(outside.path().join("out.sh"), "echo out\n").unwrap();
    std::os::unix::fs::symlink(
        outside.path().join("out.sh"),
        s.directory.path().join("link.sh"),
    )
    .unwrap();
    s.assert_refused("link.sh", "outside the project folder")
        .await;
}

#[tokio::test]
async fn a_read_only_turn_and_an_ended_turn_cannot_add_a_script() {
    let s = Session::new();
    s.drop_write_access();
    s.assert_refused("check.sh", "write access").await;

    s.hub.turn_exits.lock().unwrap().remove(&s.id);
    s.assert_refused("check.sh", "Turn ended").await;
}

#[tokio::test]
async fn a_skill_that_is_off_takes_a_script_and_stays_off() {
    let s = Session::new();
    s.hub.set_skill_enabled(s.skill_id, false).unwrap();
    let result = s
        .add_answering("check.sh", |card| {
            assert!(card.command.contains("skill is off"));
            s.decide(card, "once");
        })
        .await
        .unwrap();
    assert!(result.contains("The skill is off"), "{result}");
    assert!(!s.skill().summary.enabled);
}

#[test]
fn the_changed_part_covers_the_first_to_the_last_difference() {
    let part = |old, new| {
        let text = changed_part(old, new);
        text.strip_suffix("\nWhole new script:\n")
            .unwrap()
            .to_owned()
    };
    // The unchanged line between two differences is part of the block, so it shows on both sides.
    assert_eq!(
        part("a\nb\nc\nd", "a\nx\nc\ny\nd"),
        "Changed part, from line 2 (- current, + new):\n- b\n- c\n+ x\n+ c\n+ y\n"
    );
    assert_eq!(
        part("a\na", "a\na\na"),
        "Changed part, from line 3 (- current, + new):\n+ a\n"
    );
    assert_eq!(part("a\r\n", "a\n"), "Only line endings change.\n");
}

/// A real `notifications/cancelled` from an MCP client: rmcp keeps polling the handler, so the tool
/// itself has to drop the wait.
#[tokio::test]
async fn a_cancelled_mcp_call_expires_its_card_and_saves_nothing() {
    let s = Session::new();
    let capture = crate::permissions::DenialCapture::start();
    let stop = CancellationToken::new();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let uri = format!("http://{}/mcp", listener.local_addr().unwrap());
    let router = crate::transport::app(s.hub.clone(), "token", stop.clone());
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let client = ClientConfig::default()
        .serve(StreamableHttpClientTransport::from_config(
            StreamableHttpClientTransportConfig::with_uri(uri).auth_header("token"),
        ))
        .await
        .unwrap();
    let revision = s.skill().summary.revision;

    let arguments = serde_json::json!({
        "member_key": s.key,
        "skill_id": s.skill_id,
        "path": "check.sh",
    });
    let params = CallToolRequestParams::new("hub_skill_script_add")
        .with_arguments(arguments.as_object().unwrap().clone());
    let call = client
        .send_cancellable_request(
            ClientRequest::CallToolRequest(CallToolRequest::new(params)),
            PeerRequestOptions::no_options(),
        )
        .await
        .unwrap();
    let card = wait_until(|| s.cards().into_iter().find(|card| card.in_turn)).await;
    call.cancel(Some("the client gave up".into()))
        .await
        .unwrap();

    wait_until(|| {
        s.cards()
            .into_iter()
            .find(|other| other.id == card.id && other.status == "expired")
    })
    .await;
    assert!(
        s.hub
            .decide_permission(card.id, "once", None, None)
            .is_err(),
        "a late approval must be refused"
    );
    assert!(s.scripts().is_empty());
    assert_eq!(s.skill().summary.revision, revision);
    let log = capture.text();
    assert!(
        log.lines().any(|line| line.contains("MCP call cancelled")
            && line.contains("tool=\"hub_skill_script_add\"")
            && !line.contains(&s.key)),
        "{log}"
    );
    stop.cancel();
}

async fn wait_until<T>(mut find: impl FnMut() -> Option<T>) -> T {
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if let Some(found) = find() {
                return found;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("the card did not reach the expected state")
}
