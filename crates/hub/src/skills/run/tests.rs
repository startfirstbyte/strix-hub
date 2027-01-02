use std::sync::Arc;

use tokio_util::sync::CancellationToken;

use super::*;
use crate::agents::Provider;
use crate::permissions::{PermissionRequestView, RoomPermissionMode};
use crate::skills::{SaveOutcome, SkillDraft, SkillEdit, SkillScriptInput};
#[cfg(unix)]
use crate::skills::{SkillScript, SkillScriptMeta};

/// A room whose writer has an active turn and has loaded a skill with one script.
struct Session {
    hub: Arc<Hub>,
    directory: Arc<tempfile::TempDir>,
    room: String,
    id: i64,
    key: String,
    skill_id: i64,
    script: &'static str,
}

/// A script that writes `result.txt` in the project directory, for an interpreter this machine has.
fn marker_script() -> Option<(&'static str, &'static str)> {
    if cfg!(windows) {
        find_program(&["pwsh"])?;
        Some(("mark.ps1", "Set-Content result.txt 'from skill'\n"))
    } else {
        Some(("mark.sh", "printf 'from skill\\n' > result.txt\n"))
    }
}

impl Session {
    fn new(script: (&'static str, &'static str)) -> Self {
        let directory = Arc::new(tempfile::tempdir().unwrap());
        let hub = Arc::new(Hub::new(crate::db::open_in_memory().unwrap()));
        let room = hub
            .create_room("", "Work", directory.path().to_str(), "review")
            .unwrap()
            .code;
        let skill_id = match hub
            .create_skill(&SkillDraft {
                name: "Release".into(),
                description: "When releasing".into(),
                instructions: "Run the script.".into(),
                documents: Vec::new(),
                scripts: vec![SkillScriptInput {
                    name: script.0.into(),
                    content: script.1.into(),
                }],
            })
            .unwrap()
        {
            SaveOutcome::Saved { skill } => skill.summary.id,
            other => panic!("skill not saved: {other:?}"),
        };
        hub.set_skill_enabled(skill_id, true).unwrap();
        Self::join(hub, directory, room, Provider::Claude, skill_id, script.0)
    }

    /// Add an agent to `room` with an active Auto turn that may write and has loaded the skill.
    fn join(
        hub: Arc<Hub>,
        directory: Arc<tempfile::TempDir>,
        room: String,
        provider: Provider,
        skill_id: i64,
        script: &'static str,
    ) -> Self {
        let id = hub.launch_test_agent(&room, provider, &["Code"]).unwrap();
        hub.conn()
            .execute("UPDATE rooms SET permission_mode='auto'", [])
            .unwrap();
        let key: String = hub
            .conn()
            .query_row("SELECT session_key FROM members WHERE id=?1", [id], |row| {
                row.get(0)
            })
            .unwrap();
        hub.agent_runs
            .lock()
            .unwrap()
            .insert(id, CancellationToken::new());
        hub.turn_exits
            .lock()
            .unwrap()
            .insert(id, CancellationToken::new());
        // A chat turn the user started may write.
        let mut turn = hub.turn_start(id).unwrap();
        turn.woken_by_user = true;
        hub.begin_task_turn(id, &turn).unwrap();
        hub.load_skill(&key, skill_id).unwrap();
        Self {
            hub,
            directory,
            room,
            id,
            key,
            skill_id,
            script,
        }
    }

    /// An agent of another provider in the same room.
    fn teammate(&self) -> Self {
        Self::join(
            self.hub.clone(),
            self.directory.clone(),
            self.room.clone(),
            Provider::Codex,
            self.skill_id,
            self.script,
        )
    }

    /// An agent in a room of another project.
    fn other_project(&self) -> Self {
        let directory = Arc::new(tempfile::tempdir().unwrap());
        let room = self
            .hub
            .create_room("", "Other", directory.path().to_str(), "review")
            .unwrap()
            .code;
        Self::join(
            self.hub.clone(),
            directory,
            room,
            Provider::Claude,
            self.skill_id,
            self.script,
        )
    }

    fn with_turn(&self, change: impl FnOnce(&mut crate::hub::TurnStart)) {
        change(
            self.hub
                .active_turns
                .lock()
                .unwrap()
                .get_mut(&self.id)
                .unwrap(),
        );
    }

    fn set_mode(&self, mode: RoomPermissionMode) {
        self.with_turn(|turn| turn.permission_mode = Some(mode));
    }

    async fn wait_card(&self) -> PermissionRequestView {
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                if let Some(card) = self.card() {
                    return card;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("approval card")
    }

    /// Run the script and give the user's answer to its card.
    async fn run_answering(&self, answer: impl FnOnce(&PermissionRequestView)) -> Result<String> {
        let act = async {
            answer(&self.wait_card().await);
        };
        let (result, ()) = tokio::join!(self.run_in_time(), act);
        result
    }

    /// A run that hangs on a card nobody answers fails instead of waiting for the card to expire.
    async fn run_in_time(&self) -> Result<String> {
        tokio::time::timeout(Duration::from_secs(20), self.run())
            .await
            .expect("the run did not finish")
    }

    fn decide(&self, card: &PermissionRequestView, decision: &str) {
        self.hub
            .decide_permission(card.id, decision, None, None)
            .unwrap();
    }

    /// Expect a card for the next run and deny it.
    async fn assert_asks(&self) {
        let result = self.run_answering(|card| self.decide(card, "deny")).await;
        assert!(result.is_err());
    }

    /// Run without any card.
    async fn run_unasked(&self) -> String {
        let before = self.count("permission_requests");
        let output = self.run_in_time().await.unwrap();
        assert_eq!(self.count("permission_requests"), before);
        output
    }

    /// Answer the card of the first run with "always" in an Auto turn.
    async fn always_allow(&self) {
        self.set_mode(RoomPermissionMode::Auto);
        self.run_answering(|card| self.decide(card, "always"))
            .await
            .unwrap();
        assert_eq!(self.count("skill_script_trusts"), 1);
        let _ = std::fs::remove_file(self.marker());
    }

    fn count(&self, table: &str) -> i64 {
        self.hub
            .conn()
            .query_row(&format!("SELECT count(*) FROM {table}"), [], |row| {
                row.get(0)
            })
            .unwrap()
    }

    /// Insert a trust for the current script, as if the user had allowed it.
    fn insert_trust(&self) {
        let conn = self.hub.conn();
        let added = conn
            .execute(
                "INSERT INTO skill_script_trusts(project_id, skill_id, script_name, sha256)
                 SELECT rm.project_id, s.id, f.name, f.sha256
                 FROM rooms rm, skills s
                 JOIN skill_revision_files f ON f.revision_id = s.current_revision_id
                 WHERE rm.code = ?1 AND s.id = ?2 AND f.name = ?3",
                rusqlite::params![self.room, self.skill_id, self.script],
            )
            .unwrap();
        assert_eq!(added, 1);
    }

    /// Save `scripts` as the next revision. The turn keeps the revision it loaded.
    fn edit(&self, scripts: &[(&str, &str)]) {
        let current = self.hub.skill(self.skill_id).unwrap();
        let edit = SkillEdit {
            draft: SkillDraft {
                name: "Release".into(),
                description: "When releasing".into(),
                instructions: "Run the script.".into(),
                documents: Vec::new(),
                scripts: scripts
                    .iter()
                    .map(|&(name, content)| SkillScriptInput {
                        name: name.into(),
                        content: content.into(),
                    })
                    .collect(),
            },
            base_revision_id: current.summary.revision_id,
        };
        let saved = self.hub.edit_skill(self.skill_id, &edit).unwrap();
        assert!(matches!(saved, SaveOutcome::Saved { .. }), "{saved:?}");
    }

    fn reload(&self) {
        self.hub.load_skill(&self.key, self.skill_id).unwrap();
    }

    fn marker(&self) -> PathBuf {
        self.directory.path().join("result.txt")
    }

    fn card(&self) -> Option<crate::permissions::PermissionRequestView> {
        self.hub
            .permission_requests(&self.room)
            .unwrap()
            .into_iter()
            .find(|card| card.in_turn && card.tool_name == SKILL_SCRIPT_TOOL)
    }

    async fn run(&self) -> Result<String> {
        self.hub
            .run_skill_script(&self.key, self.skill_id, self.script)
            .await
    }

    fn tamper(&self) {
        self.hub
            .conn()
            .execute(
                "UPDATE skill_blobs SET content = CAST('echo changed' AS BLOB)",
                [],
            )
            .unwrap();
    }

    fn events(&self) -> Vec<String> {
        let conn = self.hub.conn();
        let mut stmt = conn
            .prepare("SELECT body FROM messages WHERE kind = 'event' ORDER BY id")
            .unwrap();
        stmt.query_map([], |row| row.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap()
    }
}

#[tokio::test]
async fn an_approved_run_shows_the_skill_on_the_card_and_runs_the_stored_script() {
    let Some(script) = marker_script() else {
        eprintln!("PowerShell 7 unavailable");
        return;
    };
    let s = Session::new(script);
    let approve = async {
        let card = s.wait_card().await;
        assert!(!s.marker().exists(), "script ran before approval");
        assert!(card.provider_approval);
        assert!(card.command.starts_with(&format!(
            "Skill #{} Release, revision 1\nScript {} (",
            s.skill_id, script.0
        )));
        assert!(card.command.contains(&sha256_bytes(script.1.as_bytes())));
        assert!(card.command.ends_with(script.1));
        assert!(card.script_trust);
        s.hub
            .decide_permission(card.id, "once", None, None)
            .unwrap();
    };
    let (result, ()) = tokio::join!(s.run(), approve);
    let output = result.unwrap();
    assert!(output.contains("finished"), "{output}");
    assert_eq!(
        std::fs::read_to_string(s.marker()).unwrap().trim(),
        "from skill"
    );
    let events = s.events();
    let ran = events.last().unwrap();
    assert!(
        ran.contains(&format!(
            " ran script {} from skill #{} Release (revision 1): exit",
            script.0, s.skill_id
        )),
        "{ran}"
    );
    assert!(s.hub.turn_rules(s.id).unwrap().is_empty());
}

#[tokio::test]
async fn a_declined_or_expired_run_does_not_run() {
    let Some(script) = marker_script() else {
        eprintln!("PowerShell 7 unavailable");
        return;
    };
    for outcome in ["deny", "expire"] {
        let s = Session::new(script);
        let decide = async {
            let card = s.wait_card().await;
            if outcome == "deny" {
                s.hub
                    .decide_permission(card.id, "deny", None, None)
                    .unwrap();
            } else {
                s.hub.drop_prompt_waits(s.id);
            }
        };
        let (result, ()) = tokio::join!(s.run(), decide);
        assert!(result.is_err(), "{outcome}");
        assert!(!s.marker().exists(), "{outcome}");
    }
}

#[tokio::test]
async fn a_script_whose_bytes_no_longer_match_its_hash_never_runs() {
    let Some(script) = marker_script() else {
        eprintln!("PowerShell 7 unavailable");
        return;
    };
    // Changed after the agent loaded the skill: refused before any card.
    let s = Session::new(script);
    s.tamper();
    let error = s.run().await.unwrap_err().to_string();
    assert!(error.contains("does not match its SHA-256 hash"), "{error}");
    assert!(s.card().is_none());

    // Changed while the card waited: the approval does not carry over.
    let s = Session::new(script);
    let approve = async {
        let card = s.wait_card().await;
        s.tamper();
        s.hub
            .decide_permission(card.id, "once", None, None)
            .unwrap();
    };
    let (result, ()) = tokio::join!(s.run(), approve);
    assert!(result.is_err());
    assert!(!s.marker().exists());
}

#[tokio::test]
async fn full_access_asks_for_a_script_the_project_does_not_allow() {
    let Some(script) = marker_script() else {
        eprintln!("PowerShell 7 unavailable");
        return;
    };
    let s = Session::new(script);
    s.set_mode(RoomPermissionMode::FullAccess);
    s.assert_asks().await;
    assert!(!s.marker().exists());
}

#[tokio::test]
async fn an_always_allowed_script_runs_without_a_card() {
    let Some(script) = marker_script() else {
        eprintln!("PowerShell 7 unavailable");
        return;
    };
    for mode in [RoomPermissionMode::Auto, RoomPermissionMode::FullAccess] {
        let s = Session::new(script);
        s.set_mode(mode);
        s.run_answering(|card| {
            assert!(card.script_trust, "{mode:?}");
            s.decide(card, "always");
        })
        .await
        .unwrap();
        assert_eq!(s.count("skill_script_trusts"), 1, "{mode:?}");
        let events = s.events();
        assert!(
            events.iter().any(|e| e.starts_with("Always allowed `")),
            "{events:?}"
        );
        assert!(!events.last().unwrap().contains("without asking"));
        std::fs::remove_file(s.marker()).unwrap();

        let output = s.run_unasked().await;
        assert!(output.contains("finished"), "{output}");
        assert!(s.marker().exists(), "{mode:?}");
        let ran = s.events().pop().unwrap();
        let hash = &sha256_bytes(script.1.as_bytes())[..12];
        assert!(
            ran.contains(&format!(
                " ran script {} from skill #{} Release (revision 1) without asking, because you always allow it (SHA-256 {hash}): exit",
                script.0, s.skill_id
            )),
            "{ran}"
        );
    }
}

#[tokio::test]
async fn allow_once_records_no_trust() {
    let Some(script) = marker_script() else {
        eprintln!("PowerShell 7 unavailable");
        return;
    };
    let s = Session::new(script);
    s.set_mode(RoomPermissionMode::Auto);
    s.run_answering(|card| s.decide(card, "once"))
        .await
        .unwrap();
    assert_eq!(s.count("skill_script_trusts"), 0);
    s.assert_asks().await;
}

#[tokio::test]
async fn a_legacy_room_asks_even_for_an_always_allowed_script() {
    let Some(script) = marker_script() else {
        eprintln!("PowerShell 7 unavailable");
        return;
    };
    let s = Session::new(script);
    s.with_turn(|turn| turn.permission_mode = None);
    s.insert_trust();
    let result = s
        .run_answering(|card| {
            assert!(!card.script_trust);
            assert!(
                s.hub
                    .decide_permission(card.id, "always", None, None)
                    .is_err()
            );
            s.decide(card, "deny");
        })
        .await;
    assert!(result.is_err());
    assert!(!s.marker().exists());
}

#[tokio::test]
async fn trust_follows_the_script_across_revisions() {
    let Some((name, content)) = marker_script() else {
        eprintln!("PowerShell 7 unavailable");
        return;
    };
    let s = Session::new((name, content));
    s.always_allow().await;

    // A new revision that keeps the script keeps its trust.
    s.edit(&[(name, content), ("extra.py", "print('x')\n")]);
    s.reload();
    s.run_unasked().await;

    // Changed bytes ask, and changing them back asks again.
    let changed = format!("{content}\n");
    s.edit(&[(name, &changed)]);
    assert_eq!(s.count("skill_script_trusts"), 0);
    s.reload();
    s.assert_asks().await;
    s.edit(&[(name, content)]);
    s.reload();
    s.assert_asks().await;
}

#[tokio::test]
async fn the_same_text_under_another_extension_asks() {
    let Some((name, content)) = marker_script() else {
        eprintln!("PowerShell 7 unavailable");
        return;
    };
    if find_program(&["python3", "python"]).is_none() {
        eprintln!("Python unavailable");
        return;
    }
    let mut s = Session::new((name, content));
    s.always_allow().await;
    s.edit(&[(name, content), ("mark.py", content)]);
    assert_eq!(s.count("skill_script_trusts"), 1);
    s.reload();
    s.script = "mark.py";
    s.assert_asks().await;
}

#[tokio::test]
async fn a_revision_loaded_before_an_edit_asks_and_saves_no_trust() {
    let Some((name, content)) = marker_script() else {
        eprintln!("PowerShell 7 unavailable");
        return;
    };
    let s = Session::new((name, content));
    s.always_allow().await;
    s.edit(&[(name, &format!("{content}\n"))]);
    s.run_answering(|card| s.decide(card, "always"))
        .await
        .unwrap();
    assert_eq!(s.count("skill_script_trusts"), 0);
}

#[tokio::test]
async fn trust_belongs_to_the_project_not_the_agent() {
    let Some(script) = marker_script() else {
        eprintln!("PowerShell 7 unavailable");
        return;
    };
    let s = Session::new(script);
    s.always_allow().await;

    let other = s.other_project();
    other.set_mode(RoomPermissionMode::Auto);
    other.assert_asks().await;

    let teammate = s.teammate();
    teammate.set_mode(RoomPermissionMode::Auto);
    teammate.run_unasked().await;
    assert!(teammate.marker().exists());
}

#[cfg(unix)]
#[tokio::test]
async fn a_risky_script_is_never_always_allowed() {
    let script = ("mark.sh", "rm -rf build\nprintf x > result.txt\n");
    assert!(is_dangerous(SKILL_SCRIPT_TOOL, script.1));
    let s = Session::new(script);
    s.set_mode(RoomPermissionMode::FullAccess);
    let check = |card: &PermissionRequestView| {
        assert!(card.dangerous && !card.script_trust);
        assert!(
            s.hub
                .decide_permission(card.id, "always", None, None)
                .is_err()
        );
        s.decide(card, "deny");
    };
    assert!(s.run_answering(check).await.is_err());

    // A trust left from before the text was considered risky is ignored.
    s.insert_trust();
    assert!(s.run_answering(check).await.is_err());
    assert!(!s.marker().exists());
}

#[tokio::test]
async fn a_revoked_script_asks_again() {
    let Some(script) = marker_script() else {
        eprintln!("PowerShell 7 unavailable");
        return;
    };
    let s = Session::new(script);
    s.always_allow().await;
    let trusts = s.hub.skill_script_trusts(s.skill_id).unwrap();
    s.hub.revoke_skill_script_trust(trusts[0].id).unwrap();
    s.assert_asks().await;
    assert!(!s.marker().exists());
}

#[tokio::test]
async fn a_trust_does_not_lift_the_other_checks() {
    let Some(script) = marker_script() else {
        eprintln!("PowerShell 7 unavailable");
        return;
    };
    type Break = fn(&Session);
    let cases: [(&str, Break); 3] = [
        ("write access", |s| {
            s.with_turn(|turn| turn.access = Some(crate::agents::TurnAccess::Read));
        }),
        // A task turn whose task is not running may not write.
        ("write access", |s| {
            s.with_turn(|turn| {
                turn.access = Some(crate::agents::TurnAccess::Write);
                turn.exec_task_id = Some(999);
            });
        }),
        ("does not match its SHA-256 hash", Session::tamper),
    ];
    for (expected, break_run) in cases {
        let s = Session::new(script);
        s.always_allow().await;
        break_run(&s);
        let before = s.count("permission_requests");
        let error = s.run_in_time().await.unwrap_err().to_string();
        assert!(error.contains(expected), "{error}");
        assert_eq!(s.count("permission_requests"), before);
        assert!(!s.marker().exists(), "{expected}");
    }
}

#[tokio::test]
async fn an_always_answer_that_cannot_be_used_leaves_no_trust() {
    let Some((name, content)) = marker_script() else {
        eprintln!("PowerShell 7 unavailable");
        return;
    };
    // The turn is stopped before the run sees the answer.
    let s = Session::new((name, content));
    s.set_mode(RoomPermissionMode::Auto);
    let result = s
        .run_answering(|card| {
            s.hub.agent_runs.lock().unwrap()[&s.id].cancel();
            s.decide(card, "always");
        })
        .await;
    assert!(result.is_err());
    assert_eq!(s.count("skill_script_trusts"), 0);
    assert!(!s.marker().exists());

    // The stored text changes while the card waits.
    let s = Session::new((name, content));
    s.set_mode(RoomPermissionMode::Auto);
    let result = s
        .run_answering(|card| {
            s.tamper();
            s.decide(card, "always");
        })
        .await;
    assert!(result.is_err());
    assert_eq!(s.count("skill_script_trusts"), 0);
    assert!(!s.marker().exists());

    // The user edits the script while the card waits: this run goes ahead, but nothing is saved.
    let s = Session::new((name, content));
    s.set_mode(RoomPermissionMode::Auto);
    s.run_answering(|card| {
        s.edit(&[(name, &format!("{content}\n"))]);
        s.decide(card, "always");
    })
    .await
    .unwrap();
    assert_eq!(s.count("skill_script_trusts"), 0);
    assert!(s.marker().exists());
}

#[tokio::test]
async fn trust_changes_are_logged_without_script_text() {
    let Some((name, content)) = marker_script() else {
        eprintln!("PowerShell 7 unavailable");
        return;
    };
    crate::keep_debug_callsites_enabled();
    let log = tempfile::NamedTempFile::new().unwrap();
    let subscriber = tracing_subscriber::fmt()
        .with_ansi(false)
        .with_max_level(tracing::Level::DEBUG)
        .with_writer(log.reopen().unwrap())
        .finish();
    let _guard = tracing::subscriber::set_default(subscriber);

    let s = Session::new((name, content));
    s.always_allow().await;
    s.run_unasked().await;
    let trusts = s.hub.skill_script_trusts(s.skill_id).unwrap();
    s.hub.revoke_skill_script_trust(trusts[0].id).unwrap();
    s.insert_trust();
    s.edit(&[(name, &format!("{content}\n"))]);

    let log = std::fs::read_to_string(log.path()).unwrap();
    for (message, field) in [
        ("Skill script always allowed", "request_id="),
        ("Running skill script", "trusted=true"),
        ("Skill script trust revoked", "trust="),
        ("Skill script trusts removed", "trusts=1"),
    ] {
        assert!(
            log.lines()
                .any(|line| line.contains(message) && line.contains(field)),
            "{message}: {log}"
        );
    }
    assert!(
        !log.contains(name) && !log.contains("from skill\\n"),
        "{log}"
    );
}

#[tokio::test]
async fn unloaded_skills_unknown_scripts_and_read_only_turns_are_refused_without_a_card() {
    let s = Session::new(("mark.py", "print('x')\n"));
    let unknown = s
        .hub
        .run_skill_script(&s.key, s.skill_id, "other.py")
        .await
        .unwrap_err();
    assert!(unknown.to_string().contains("has no script named other.py"));

    s.hub
        .active_turns
        .lock()
        .unwrap()
        .get_mut(&s.id)
        .unwrap()
        .skill_revisions
        .clear();
    let unloaded = s.run().await.unwrap_err();
    assert!(unloaded.to_string().contains("Load skill"), "{unloaded}");

    s.hub.load_skill(&s.key, s.skill_id).unwrap();
    s.hub
        .active_turns
        .lock()
        .unwrap()
        .get_mut(&s.id)
        .unwrap()
        .access = Some(crate::agents::TurnAccess::Read);
    let read_only = s.run().await.unwrap_err();
    assert!(
        read_only.to_string().contains("write access"),
        "{read_only}"
    );
    assert!(s.card().is_none());
}

#[tokio::test]
async fn a_run_after_the_turn_ends_is_refused() {
    let s = Session::new(("mark.py", "print('x')\n"));
    s.hub.turn_exits.lock().unwrap().remove(&s.id);
    assert!(
        s.run()
            .await
            .unwrap_err()
            .to_string()
            .contains("Turn ended")
    );
}

#[test]
fn programs_come_only_from_absolute_path_folders() {
    assert_eq!(interpreter_args(Interpreter::Python), ["-I"]);
    let names = interpreter_args(Interpreter::Pwsh);
    assert_eq!(names.last(), Some(&"-File"));
    assert!(interpreter_args(Interpreter::Sh).is_empty());
    assert!(
        is_store_alias_folder(Path::new("C:/Users/u/AppData/Local/Microsoft/WindowsApps"))
            == cfg!(windows)
    );
    assert!(!is_store_alias_folder(Path::new("C:/Program Files/nodejs")));
}

/// Wait until `path` exists, up to `limit`, for a script that may have been left running.
#[cfg(unix)]
async fn exists_within(path: &Path, limit: Duration) -> bool {
    let deadline = tokio::time::Instant::now() + limit;
    while tokio::time::Instant::now() < deadline {
        if path.exists() {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    path.exists()
}

#[cfg(unix)]
#[tokio::test]
async fn cancelling_the_turn_after_approval_stops_the_script() {
    let s = Session::new(("slow.sh", "sleep 3\nprintf x > result.txt\n"));
    let approve_then_cancel = async {
        let card = s.wait_card().await;
        s.hub
            .decide_permission(card.id, "once", None, None)
            .unwrap();
        tokio::time::sleep(Duration::from_millis(500)).await;
        s.hub
            .agent_runs
            .lock()
            .unwrap()
            .get(&s.id)
            .unwrap()
            .cancel();
    };
    let (result, ()) = tokio::join!(s.run(), approve_then_cancel);
    let error = result.unwrap_err().to_string();
    assert!(error.contains("cancelled"), "{error}");
    assert!(
        !exists_within(&s.marker(), Duration::from_secs(4)).await,
        "the script kept running after the turn was cancelled"
    );
    assert!(
        s.events()
            .last()
            .unwrap()
            .contains("stopped before it finished"),
        "{:?}",
        s.events()
    );
    assert!(s.hub.running_scripts.lock().unwrap().is_empty());
}

#[cfg(unix)]
#[tokio::test]
async fn an_always_allowed_script_does_not_run_twice_at_once() {
    let s = Session::new(("slow.sh", "sleep 1\nprintf x >> result.txt\n"));
    s.set_mode(RoomPermissionMode::Auto);
    s.insert_trust();
    let retry = async {
        tokio::time::sleep(Duration::from_millis(300)).await;
        s.run().await
    };
    let (first, second) = tokio::join!(s.run(), retry);
    first.unwrap();
    let error = second.unwrap_err().to_string();
    assert!(error.contains("already running"), "{error}");
    assert_eq!(std::fs::read_to_string(s.marker()).unwrap(), "x");
    s.run().await.unwrap();
    assert_eq!(std::fs::read_to_string(s.marker()).unwrap(), "xx");
}

#[cfg(unix)]
#[tokio::test]
async fn a_retry_while_an_approved_script_runs_shows_no_card() {
    let s = Session::new(("slow.sh", "sleep 1\nprintf x >> result.txt\n"));
    s.set_mode(RoomPermissionMode::Auto);
    let retry = async {
        tokio::time::sleep(Duration::from_millis(300)).await;
        s.run_in_time().await
    };
    let (first, second) = tokio::join!(s.run_answering(|card| s.decide(card, "once")), retry);
    first.unwrap();
    let error = second.unwrap_err().to_string();
    assert!(error.contains("already running"), "{error}");
    assert_eq!(s.count("permission_requests"), 1);
    assert_eq!(std::fs::read_to_string(s.marker()).unwrap(), "x");
    // Once the run ends, the script can be asked for again.
    s.assert_asks().await;
}

#[cfg(unix)]
fn script_run(project: &Path, content: &str) -> ScriptRun {
    let name = "bg.sh";
    ScriptRun {
        skill_id: 1,
        skill_name: "Release".into(),
        revision: 1,
        script: SkillScript {
            meta: SkillScriptMeta {
                id: 1,
                name: name.into(),
                interpreter: Interpreter::Sh,
                sha256: sha256_bytes(content.as_bytes()),
                size_bytes: content.len() as i64,
            },
            content: content.into(),
        },
        folder: project.to_path_buf(),
        program: PathBuf::from("/bin/sh"),
    }
}

#[cfg(unix)]
#[tokio::test]
async fn a_time_limit_stops_background_processes_of_the_script() {
    let project = tempfile::tempdir().unwrap();
    let run = script_run(
        project.path(),
        "(sleep 2; printf x > result.txt) &\nsleep 30\n",
    );
    let error = execute_within(&run, Duration::from_millis(500))
        .await
        .unwrap_err()
        .to_string();
    assert!(error.contains("timed out"), "{error}");
    assert!(
        !exists_within(&project.path().join("result.txt"), Duration::from_secs(3)).await,
        "a background process outlived the time limit"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn a_background_child_holding_stdout_does_not_block_the_result() {
    let project = tempfile::tempdir().unwrap();
    let run = script_run(project.path(), "sleep 30 &\necho done\n");
    let started = std::time::Instant::now();
    let output = execute_within(&run, Duration::from_secs(20)).await.unwrap();
    assert!(output.contains("done"), "{output}");
    assert!(started.elapsed() < Duration::from_secs(10), "{output}");
}

#[cfg(unix)]
#[tokio::test]
async fn the_script_runs_from_a_folder_under_the_runs_root() {
    let s = Session::new(("where.sh", "printf '%s' \"$0\"\n"));
    let approve = async {
        let card = s.wait_card().await;
        s.hub
            .decide_permission(card.id, "once", None, None)
            .unwrap();
    };
    let (result, ()) = tokio::join!(s.run(), approve);
    let output = result.unwrap();
    let path = output.lines().last().unwrap();
    assert!(
        Path::new(path).starts_with(runs_root()),
        "{path} is not under {}",
        runs_root().display()
    );
}

#[tokio::test]
async fn a_second_request_for_a_script_that_waits_for_approval_is_refused() {
    let s = Session::new(("mark.py", "print('x')\n"));
    let second = async {
        let first = s.wait_card().await;
        let error = s.run().await.unwrap_err().to_string();
        assert!(error.contains("already waiting"), "{error}");
        let cards = s
            .hub
            .permission_requests(&s.room)
            .unwrap()
            .into_iter()
            .filter(|card| card.tool_name == SKILL_SCRIPT_TOOL)
            .count();
        assert_eq!(cards, 1);
        s.hub
            .decide_permission(first.id, "deny", None, None)
            .unwrap();
    };
    let (first, ()) = tokio::join!(s.run(), second);
    assert!(first.is_err());
}

#[tokio::test]
async fn general_room_runs_skill_script() {
    let Some(script) = marker_script() else {
        return;
    };
    let source = Session::new(script);
    let room = source.hub.create_test_general_room();
    let scratch = source.hub.room_storage_folder(room.id).unwrap().unwrap();
    let s = Session::join(
        source.hub.clone(),
        source.directory.clone(),
        room.code,
        Provider::Codex,
        source.skill_id,
        script.0,
    );
    let error = s
        .hub
        .add_skill_script(&s.key, s.skill_id, "file.sh")
        .await
        .unwrap_err();
    assert!(error.to_string().contains("no project folder"), "{error}");
    s.run_answering(|card| s.decide(card, "once"))
        .await
        .unwrap();
    assert_eq!(
        std::fs::read_to_string(scratch.join("result.txt"))
            .unwrap()
            .trim(),
        "from skill"
    );
    assert_eq!(s.count("skill_script_trusts"), 0);
    s.hub.turn_exits.lock().unwrap()[&s.id].cancel();
    s.hub.delete_room(&s.room).await.unwrap();
    std::fs::remove_dir(scratch.parent().unwrap()).unwrap();
}
