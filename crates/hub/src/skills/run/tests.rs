use tokio_util::sync::CancellationToken;

use super::*;
use crate::agents::Provider;
use crate::permissions::RoomPermissionMode;
use crate::skills::{SaveOutcome, SkillDraft, SkillScriptInput};
#[cfg(unix)]
use crate::skills::{SkillScript, SkillScriptMeta};

/// A room whose writer has an active turn and has loaded a skill with one script.
struct Session {
    hub: Hub,
    directory: tempfile::TempDir,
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
        let directory = tempfile::tempdir().unwrap();
        let hub = Hub::new(
            crate::db::open_in_memory().unwrap(),
            "http://127.0.0.1:7777",
        );
        let room = hub
            .create_room("", "Work", directory.path().to_str(), "review")
            .unwrap()
            .code;
        let id = hub
            .launch_test_agent(&room, Provider::Claude, &["Code"])
            .unwrap();
        hub.conn()
            .execute("UPDATE rooms SET permission_mode='manual'", [])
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
        hub.load_skill(&key, skill_id).unwrap();
        Self {
            hub,
            directory,
            room,
            id,
            key,
            skill_id,
            script: script.0,
        }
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
        tokio::task::yield_now().await;
        assert!(!s.marker().exists(), "script ran before approval");
        let card = s.card().expect("approval card");
        assert!(card.provider_approval);
        assert!(card.command.starts_with(&format!(
            "Skill #{} Release, revision 1\nScript {} (",
            s.skill_id, script.0
        )));
        assert!(card.command.contains(&sha256_bytes(script.1.as_bytes())));
        assert!(card.command.ends_with(script.1));
        assert!(
            s.hub
                .decide_permission(card.id, "always", None, None)
                .is_err(),
            "a script card never saves a rule"
        );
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
            tokio::task::yield_now().await;
            let card = s.card().expect("approval card");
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
        tokio::task::yield_now().await;
        let card = s.card().expect("approval card");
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
async fn full_access_still_asks_before_every_run() {
    let Some(script) = marker_script() else {
        eprintln!("PowerShell 7 unavailable");
        return;
    };
    let s = Session::new(script);
    s.hub
        .active_turns
        .lock()
        .unwrap()
        .get_mut(&s.id)
        .unwrap()
        .permission_mode = Some(RoomPermissionMode::FullAccess);
    let deny = async {
        tokio::task::yield_now().await;
        let card = s.card().expect("Full access asks too");
        s.hub
            .decide_permission(card.id, "deny", None, None)
            .unwrap();
    };
    let (result, ()) = tokio::join!(s.run(), deny);
    assert!(result.is_err());
    assert!(!s.marker().exists());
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
        tokio::task::yield_now().await;
        let card = s.card().expect("approval card");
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
        tokio::task::yield_now().await;
        let card = s.card().expect("approval card");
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
        tokio::task::yield_now().await;
        let first = s.card().expect("approval card");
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
