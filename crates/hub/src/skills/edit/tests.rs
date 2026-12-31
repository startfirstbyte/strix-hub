use std::time::Duration;

use tokio_util::sync::CancellationToken;

use super::*;
use crate::agents::{Provider, TurnAccess};
use crate::permissions::{PermissionRequestView, RoomPermissionMode};
use crate::skills::{RESTORE_TO_EDIT, SkillDocumentInput, SkillScriptInput};

const INSTRUCTIONS: &str = "Check the notes.\nRun the script.\nTell the user.\n";

/// An agent with an active turn.
struct Agent {
    id: i64,
    key: String,
}

/// A room with an agent in an Auto turn that loaded a skill with a document and a script.
struct Session {
    hub: Arc<Hub>,
    _directory: tempfile::TempDir,
    room: String,
    agent: Agent,
    skill_id: i64,
}

fn draft(instructions: &str) -> SkillDraft {
    SkillDraft {
        name: "Release".into(),
        description: "When releasing".into(),
        instructions: instructions.into(),
        documents: vec![SkillDocumentInput {
            name: "guide.md".into(),
            content: "Guide".into(),
        }],
        scripts: vec![SkillScriptInput {
            name: "check.sh".into(),
            content: "echo one\n".into(),
        }],
    }
}

fn instructions(text: &str) -> SkillChange {
    SkillChange {
        instructions: Some(text.into()),
        ..SkillChange::default()
    }
}

impl Session {
    fn new() -> Self {
        Self::with(Provider::Claude, INSTRUCTIONS)
    }

    fn with(provider: Provider, text: &str) -> Self {
        let directory = tempfile::tempdir().unwrap();
        let hub = Arc::new(Hub::new(crate::db::open_in_memory().unwrap()));
        let room = hub
            .create_room("", "Work", directory.path().to_str(), "review")
            .unwrap()
            .code;
        let SaveOutcome::Saved { skill } = hub.create_skill(&draft(text)).unwrap() else {
            panic!("skill not saved");
        };
        let skill_id = skill.summary.id;
        hub.set_skill_enabled(skill_id, true).unwrap();
        hub.conn()
            .execute("UPDATE rooms SET permission_mode='auto'", [])
            .unwrap();
        let agent = join(&hub, &room, provider);
        let session = Self {
            hub,
            _directory: directory,
            room,
            agent,
            skill_id,
        };
        session.load(&session.agent);
        session
    }

    fn load(&self, agent: &Agent) {
        self.hub.load_skill(&agent.key, self.skill_id).unwrap();
    }

    fn set_turn(&self, mode: Option<RoomPermissionMode>, access: TurnAccess) {
        let mut turns = self.hub.active_turns.lock().unwrap();
        let turn = turns.get_mut(&self.agent.id).unwrap();
        turn.permission_mode = mode;
        turn.access = Some(access);
    }

    fn cards(&self) -> Vec<PermissionRequestView> {
        self.hub.permission_requests(&self.room).unwrap()
    }

    fn skill(&self) -> SkillDetail {
        self.hub.skill(self.skill_id).unwrap()
    }

    /// The user's own edit in the desktop app.
    fn user_edits(&self, text: &str) {
        let edit = SkillEdit {
            base_revision_id: self.skill().summary.revision_id,
            draft: draft(text),
        };
        let outcome = self.hub.edit_skill(self.skill_id, &edit).unwrap();
        assert!(matches!(outcome, SaveOutcome::Saved { .. }), "{outcome:?}");
    }

    async fn change(&self, change: SkillChange) -> Result<String> {
        tokio::time::timeout(
            Duration::from_secs(20),
            self.hub
                .change_skill(&self.agent.key, self.skill_id, change),
        )
        .await
        .expect("the request did not finish")
    }

    /// The first `count` cards that wait for an answer.
    async fn waiting_cards(&self, count: usize) -> Vec<PermissionRequestView> {
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let mut cards = self.cards();
                cards.retain(|card| card.in_turn);
                if cards.len() >= count {
                    return cards;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("approval card")
    }

    /// Ask for `change` and let `answer` act on the waiting card.
    async fn change_answering(
        &self,
        change: SkillChange,
        answer: impl FnOnce(&PermissionRequestView),
    ) -> Result<String> {
        let act = async { answer(&self.waiting_cards(1).await[0]) };
        let (result, ()) = tokio::join!(self.change(change), act);
        result
    }

    fn decide(&self, card: &PermissionRequestView, decision: &str) {
        self.hub
            .decide_permission(card.id, decision, None, None)
            .unwrap();
    }

    fn events(&self) -> Vec<String> {
        let conn = self.hub.conn();
        let mut statement = conn
            .prepare("SELECT body FROM messages WHERE kind='event' ORDER BY id")
            .unwrap();
        statement
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap()
    }

    /// The room events that say an allowed change was not saved.
    fn unsaved_events(&self) -> usize {
        let unsaved = format!(
            " could not save changes to skill #{} Release, although they were allowed. Nothing was saved.",
            self.skill_id
        );
        self.events()
            .iter()
            .filter(|event| event.ends_with(&unsaved))
            .count()
    }

    /// The change is refused with `expected` before any card opens, and nothing is saved.
    async fn assert_refused(&self, change: SkillChange, expected: &str) {
        let (cards, revision) = (self.cards().len(), self.skill().summary.revision);
        let error = self.change(change).await.unwrap_err().to_string();
        assert!(error.contains(expected), "{expected}: {error}");
        assert_eq!(self.cards().len(), cards, "{expected}");
        assert_eq!(self.skill().summary.revision, revision, "{expected}");
    }
}

fn join(hub: &Arc<Hub>, room: &str, provider: Provider) -> Agent {
    let id = hub.launch_test_agent(room, provider, &["Code"]).unwrap();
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
    hub.active_turns
        .lock()
        .unwrap()
        .get_mut(&id)
        .unwrap()
        .permission_mode = Some(RoomPermissionMode::Auto);
    Agent { id, key }
}

#[tokio::test]
async fn an_allowed_edit_saves_a_revision() {
    let change = || SkillChange {
        name: Some(" Ship ".into()),
        description: Some("When shipping".into()),
        instructions: Some("Check the notes.\nRun the checks.\nTell the user.\n".into()),
    };
    // Every permission mode asks, in read turns too, whatever the provider.
    for provider in [Provider::Claude, Provider::Codex] {
        for mode in [
            Some(RoomPermissionMode::Auto),
            Some(RoomPermissionMode::FullAccess),
            None,
        ] {
            for access in [TurnAccess::Read, TurnAccess::Write] {
                let s = Session::with(provider, INSTRUCTIONS);
                s.set_turn(mode, access);
                let before = s.skill();
                let result = s
                    .change_answering(change(), |card| {
                        assert_eq!(card.tool_name, SKILL_EDIT_TOOL);
                        assert!(!card.script_trust && !card.dangerous);
                        assert_eq!(
                            card.command,
                            format!(
                                "Change the name, description and instructions of skill #{} Release\nRevision 1, skill is on. Documents and scripts stay as they are.\n\nName:\n- Release\n+ Ship\n\nWhen to use:\n- When releasing\n+ When shipping\n\nInstructions:\nChanged part, from line 2 (- current, + new):\n- Run the script.\n+ Run the checks.\n",
                                s.skill_id
                            )
                        );
                        assert_eq!(s.skill().summary.revision, 1, "saved before approval");
                        let always = s.hub.decide_permission(card.id, "always", None, None);
                        assert!(always.is_err());
                        s.decide(card, "once");
                    })
                    .await
                    .unwrap();
                assert!(result.contains("saved as revision 2"), "{result}");

                let skill = s.skill();
                assert_eq!(skill.summary.name, "Ship");
                assert_eq!(skill.summary.description, "When shipping");
                assert_eq!(
                    skill.instructions,
                    "Check the notes.\nRun the checks.\nTell the user.\n"
                );
                assert!(skill.summary.enabled);
                assert_eq!(skill.documents[0].name, before.documents[0].name);
                assert_eq!(skill.scripts[0].sha256, before.scripts[0].sha256);

                let events = s.events();
                let [.., allowed, saved] = events.as_slice() else {
                    panic!("{events:?}");
                };
                assert!(
                    allowed.starts_with("Allowed once `Change the name, description and")
                        && !allowed.contains("Run the"),
                    "{allowed}"
                );
                assert!(
                    saved.ends_with(&format!(
                        " changed the name, description and instructions of skill #{} Release (revision 2).",
                        s.skill_id
                    )),
                    "{saved}"
                );
                let (delivery, rules): (Option<String>, i64) = s
                    .hub
                    .conn()
                    .query_row(
                        "SELECT delivery, (SELECT count(*) FROM permission_rules)
                         FROM permission_requests",
                        [],
                        |row| Ok((row.get(0)?, row.get(1)?)),
                    )
                    .unwrap();
                assert_eq!((delivery, rules), (None, 0));
            }
        }
    }
}

#[tokio::test]
async fn a_denied_edit_saves_nothing() {
    let s = Session::new();
    let error = s
        .change_answering(instructions("Skip the checks."), |card| {
            s.decide(card, "deny");
        })
        .await
        .unwrap_err();
    assert!(error.to_string().contains("declined"), "{error}");
    let events = s.events();
    let denied = events.last().unwrap();
    assert!(
        denied.starts_with("User denied permission for `Change the instructions")
            && !denied.contains("Skip the checks."),
        "{denied}"
    );

    // Nobody answers, so the approval wait passes on the paused clock.
    tokio::time::pause();
    let error = s
        .hub
        .change_skill(&s.agent.key, s.skill_id, instructions("Skip the checks."))
        .await
        .unwrap_err();
    assert!(error.to_string().contains("expired"), "{error}");
    let cards = s.cards();
    assert_eq!(cards.len(), 2);
    assert_eq!(cards[1].status, "expired");
    assert_eq!(s.skill().summary.revision, 1);
    assert_eq!(s.unsaved_events(), 0);
}

#[tokio::test]
async fn a_stale_edit_is_not_saved() {
    let s = Session::new();
    let error = s
        .change_answering(instructions("From the agent."), |card| {
            s.user_edits("From the user.");
            s.decide(card, "once");
        })
        .await
        .unwrap_err();
    assert!(
        error.to_string().contains("changed while the card waited"),
        "{error}"
    );
    assert_eq!(s.skill().instructions, "From the user.");
    assert_eq!(s.unsaved_events(), 1);

    s.load(&s.agent);
    let error = s
        .change_answering(instructions("From the agent."), |card| {
            s.hub.archive_skill(s.skill_id).unwrap();
            s.decide(card, "once");
        })
        .await
        .unwrap_err();
    assert_eq!(error.to_string(), RESTORE_TO_EDIT);
    assert_eq!(s.skill().summary.revision, 2);
    assert_eq!(s.unsaved_events(), 2);

    // Two agents change one revision: the first allowed change wins.
    let s = Session::new();
    let second = join(&s.hub, &s.room, Provider::Codex);
    s.load(&second);
    let act = async {
        let cards = s.waiting_cards(2).await;
        let first = cards.iter().find(|card| card.member_id == s.agent.id);
        let other = cards.iter().find(|card| card.member_id == second.id);
        // Asking again while the card waits opens no second card.
        let again = s.change(instructions("From the first.")).await.unwrap_err();
        assert!(again.to_string().contains("already waiting"), "{again}");
        s.decide(first.unwrap(), "once");
        tokio::time::timeout(Duration::from_secs(5), async {
            while s.skill().summary.revision == 1 {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("the first change was not saved");
        s.decide(other.unwrap(), "once");
    };
    let (first, other, ()) = tokio::join!(
        s.change(instructions("From the first.")),
        s.hub
            .change_skill(&second.key, s.skill_id, instructions("From the second.")),
        act
    );
    first.unwrap();
    let error = other.unwrap_err();
    assert!(
        error.to_string().contains("changed while the card waited"),
        "{error}"
    );
    assert_eq!(s.skill().instructions, "From the first.");
    assert_eq!(s.skill().summary.revision, 2);
    assert_eq!(s.unsaved_events(), 1);
}

#[tokio::test]
async fn disabling_a_skill_while_approval_waits_rejects_the_edit() {
    let s = Session::new();
    let error = s
        .change_answering(instructions("From the agent."), |card| {
            s.hub.set_skill_enabled(s.skill_id, false).unwrap();
            s.decide(card, "once");
        })
        .await
        .unwrap_err();
    assert!(error.to_string().contains("is off"), "{error}");
    assert_eq!(s.skill().summary.revision, 1);
    assert_eq!(s.skill().instructions, INSTRUCTIONS);
    assert_eq!(s.unsaved_events(), 1);

    // The user can still edit a skill that is off.
    s.user_edits("From the user.");
    assert_eq!(s.skill().summary.revision, 2);
}

#[tokio::test]
async fn a_stopped_turn_drops_the_edit() {
    let s = Session::new();
    let result = s
        .change_answering(instructions("From the agent."), |_| {
            s.hub.turn_exits.lock().unwrap()[&s.agent.id].cancel();
        })
        .await;
    assert!(result.is_err());
    assert!(s.cards().iter().all(|card| card.status == "expired"));
    assert_eq!(s.skill().summary.revision, 1);

    // A Hub restart expires the waiting cards, so a late answer saves nothing.
    let s = Session::new();
    let result = s
        .change_answering(instructions("From the agent."), |card| {
            s.hub.expire_provider_approvals(None).unwrap();
            assert!(
                s.hub
                    .decide_permission(card.id, "once", None, None)
                    .is_err()
            );
            s.hub.turn_exits.lock().unwrap()[&s.agent.id].cancel();
        })
        .await;
    assert!(result.is_err());
    assert_eq!(s.skill().summary.revision, 1);
    assert_eq!(s.unsaved_events(), 0);
}

#[tokio::test]
async fn an_edit_needs_a_loaded_skill() {
    let change = || instructions("From the agent.");
    let s = Session::new();
    s.hub
        .begin_task_turn(s.agent.id, &{
            let mut turn = s.hub.turn_start(s.agent.id).unwrap();
            turn.woken_by_user = true;
            turn
        })
        .unwrap();
    // A skill that is not loaded gets one answer, so the tool cannot probe for skills.
    let refusal = |id: i64| format!("Load skill #{id} with hub_skill in this turn");
    s.assert_refused(change(), &refusal(s.skill_id)).await;
    s.hub.set_skill_enabled(s.skill_id, false).unwrap();
    s.assert_refused(change(), &refusal(s.skill_id)).await;
    s.hub.archive_skill(s.skill_id).unwrap();
    s.assert_refused(change(), &refusal(s.skill_id)).await;
    let missing = s.hub.change_skill(&s.agent.key, 999, change()).await;
    let missing = missing.unwrap_err().to_string();
    assert!(missing.contains(&refusal(999)), "{missing}");
    s.hub.restore_skill(s.skill_id).unwrap();
    s.hub.set_skill_enabled(s.skill_id, true).unwrap();

    s.load(&s.agent);
    s.user_edits("From the user.");
    s.assert_refused(change(), "changed since you loaded it")
        .await;

    s.load(&s.agent);
    s.hub.set_skill_enabled(s.skill_id, false).unwrap();
    s.assert_refused(change(), "is off or archived").await;

    s.hub.set_skill_enabled(s.skill_id, true).unwrap();
    s.hub.archive_skill(s.skill_id).unwrap();
    s.assert_refused(change(), "is off or archived").await;

    s.hub.turn_exits.lock().unwrap().remove(&s.agent.id);
    s.assert_refused(change(), "Turn ended").await;
}

#[tokio::test]
async fn an_invalid_edit_opens_no_card() {
    let s = Session::new();
    let name = |name: &str| SkillChange {
        name: Some(name.into()),
        ..SkillChange::default()
    };
    let description = |description: &str| SkillChange {
        description: Some(description.into()),
        ..SkillChange::default()
    };
    for (change, expected) in [
        (name("  "), "Enter a name"),
        (name(&"n".repeat(81)), "80 characters or fewer"),
        (description(""), "Describe when to use this skill"),
        (description(&"d".repeat(301)), "300 characters or fewer"),
        (instructions("  \n"), "Enter instructions"),
        (instructions(&"i".repeat(32 * 1024 + 1)), "32 KB or smaller"),
        (name("Re\u{200b}lease"), "hidden character"),
        (description("When \u{202e}releasing"), "hidden character"),
        (instructions("Run \u{7}it."), "hidden character"),
        (SkillChange::default(), "Nothing to change"),
        (instructions(INSTRUCTIONS), "Nothing to change"),
        (name(" Release "), "Nothing to change"),
    ] {
        s.assert_refused(change, expected).await;
    }

    // A removed line is on the card too.
    let s = Session::with(Provider::Claude, "Run\u{200b} it.");
    s.assert_refused(instructions("Run it."), "hidden character")
        .await;
}

#[tokio::test]
async fn an_edit_with_command_text_can_be_allowed() {
    let risky = "Never run `rm -rf build` or `git push --force`.";
    let s = Session::new();
    for text in [risky, "Ask first."] {
        s.change_answering(instructions(text), |card| {
            assert!(!card.dangerous, "{}", card.command);
            assert!(card.command.contains("rm -rf build"), "{}", card.command);
            s.decide(card, "once");
        })
        .await
        .unwrap();
        assert_eq!(s.skill().instructions, text);
        s.load(&s.agent);
    }
}

#[tokio::test]
async fn an_oversized_edit_is_rejected() {
    let long = "A line of the instructions.\n".repeat(1_000);
    let s = Session::new();
    s.assert_refused(instructions(&long), "Make smaller edits")
        .await;

    // A small change to a long skill fits, because the card shows only the changed lines.
    let s = Session::with(Provider::Claude, &long);
    let changed = format!("{long}One more line.\n");
    s.change_answering(instructions(&changed), |card| {
        assert!(card.command.len() < 500, "{}", card.command);
        s.decide(card, "once");
    })
    .await
    .unwrap();
    assert_eq!(s.skill().instructions, changed);
}

#[test]
fn the_card_states_line_break_and_final_newline_changes() {
    let changes = |old, new| {
        instruction_changes(old, new)
            .strip_prefix("\nInstructions:\n")
            .unwrap()
            .to_owned()
    };
    assert_eq!(
        changes("a\nb\n", "a\nb"),
        "The newline at the end is removed.\n"
    );
    assert_eq!(changes("a", "a\n"), "A newline is added at the end.\n");
    assert_eq!(changes("a\r\nb", "a\nb"), "CRLF line breaks become LF.\n");
    assert_eq!(changes("a\nb", "a\r\nb"), "Line breaks become CRLF.\n");
    // A change of kind stays one sentence beside the changed lines.
    assert_eq!(
        changes("a\r\nb\r\n", "a\nc\n"),
        "CRLF line breaks become LF.\nChanged part, from line 2 (- current, + new):\n- b\n+ c\n"
    );
    assert_eq!(
        changes("a\n\nb", "a\nb"),
        "Changed part, from line 2 (- current, + new):\n- \n"
    );
    // Mixed breaks show every carriage return that differs.
    assert_eq!(
        changes("a\r\nb\nc", "a\nb\r\nc"),
        "Changed part, from line 1 (- current, + new):\n- a\r\n- b\n+ a\n+ b\r\n"
    );
}

#[tokio::test]
async fn a_carriage_return_is_marked_on_the_card() {
    let s = Session::new();
    let text = "Check the notes.\rRun the script.";
    s.change_answering(instructions(text), |card| {
        assert!(!card.command.contains('\r'), "{:?}", card.command);
        assert!(
            card.command
                .contains("+ Check the notes.\u{240d}Run the script.\n"),
            "{}",
            card.command
        );
        assert!(
            card.command
                .ends_with("\u{240d} marks a carriage return.\n")
        );
        s.decide(card, "once");
    })
    .await
    .unwrap();
    assert_eq!(s.skill().instructions, text);
}

#[tokio::test]
async fn saves_and_refusals_are_logged_without_skill_text() {
    crate::keep_debug_callsites_enabled();
    let log = tempfile::NamedTempFile::new().unwrap();
    let subscriber = tracing_subscriber::fmt()
        .with_ansi(false)
        .with_max_level(tracing::Level::DEBUG)
        .with_writer(log.reopen().unwrap())
        .finish();
    let _guard = tracing::subscriber::set_default(subscriber);

    let s = Session::new();
    s.assert_refused(instructions("secret\u{200b}text"), "hidden character")
        .await;
    s.change_answering(instructions("secret text"), |card| s.decide(card, "once"))
        .await
        .unwrap();
    // The next change is stale, and the room cannot take the event that says so.
    s.load(&s.agent);
    s.change_answering(instructions("secret draft"), |card| {
        s.user_edits("secret edit");
        s.hub
            .conn()
            .execute_batch(
                "CREATE TRIGGER no_events BEFORE INSERT ON messages WHEN NEW.kind = 'event'
                 BEGIN SELECT RAISE(ABORT, 'events are off'); END",
            )
            .unwrap();
        s.decide(card, "once");
    })
    .await
    .unwrap_err();

    let room_id: i64 = s
        .hub
        .conn()
        .query_row(
            "SELECT room_id FROM members WHERE id=?1",
            [s.agent.id],
            |row| row.get(0),
        )
        .unwrap();
    let log = std::fs::read_to_string(log.path()).unwrap();
    let member = format!("member={}", s.agent.id);
    let room = format!("room={room_id}");
    for (message, fields) in [
        (
            "Permission denied",
            ["tool=\"SkillEdit\"", "source=\"not_reviewable\""],
        ),
        ("Skill changed for an agent", ["revision=2", "skill="]),
        (
            "Could not post the unsaved skill change",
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
    for private in ["secret", "Release", "Run the script"] {
        assert!(!log.contains(private), "{private}: {log}");
    }
}

/// The card check and the insert share one lock, so two identical calls cannot both wait.
#[tokio::test]
async fn an_identical_skill_card_is_not_opened_twice() {
    use crate::skills::{SKILL_SCRIPT_ADD_TOOL, SKILL_SCRIPT_TOOL};
    for tool in [SKILL_EDIT_TOOL, SKILL_SCRIPT_TOOL, SKILL_SCRIPT_ADD_TOOL] {
        let s = Session::new();
        let first = s.hub.provider_approval_id(s.agent.id, tool, "card", None);
        let second = async {
            let card = s.waiting_cards(1).await.remove(0);
            let again = tokio::time::timeout(
                Duration::from_secs(2),
                s.hub.provider_approval_id(s.agent.id, tool, "card", None),
            )
            .await;
            let waiting = s.cards().len();
            s.decide(&card, "once");
            (again, waiting)
        };
        let (first, (again, waiting)) = tokio::join!(first, second);

        assert_eq!(waiting, 1, "{tool}");
        let again = again
            .unwrap_or_else(|_| panic!("{tool}: the second call waits"))
            .unwrap_err()
            .to_string();
        assert!(again.contains("already waiting"), "{tool}: {again}");
        assert!(first.unwrap().is_some(), "{tool}");
    }
}

/// Claude Code's own rules can block `hub_skill_edit`. What the Hub records of that block reaches
/// room events and other agents' prompts.
#[tokio::test]
async fn claude_permission_records_of_a_skill_edit_have_no_skill_text() {
    const CALL: &str = "mcp__strix__hub_skill_edit";
    let s = Session::new();
    let input = serde_json::json!({"member_key": s.agent.key, "skill_id": s.skill_id,
        "name": "private-name", "description": "private-description",
        "instructions": "private-instructions"});

    let (hub, key, asked) = (s.hub.clone(), s.agent.key.clone(), input.clone());
    let waiting =
        tokio::spawn(async move { hub.claude_permission(Some(&key), CALL, &asked).await });
    let card = s.waiting_cards(1).await.remove(0);
    s.decide(&card, "deny");
    waiting.await.unwrap();

    // The same block, first reported in the turn's final result.
    let denial = crate::permissions::Denial {
        tool_name: CALL.into(),
        input,
    };
    s.hub
        .add_turn_denials(s.agent.id, std::slice::from_ref(&denial), 0)
        .unwrap();
    s.hub
        .add_permission_requests(s.agent.id, &[denial])
        .unwrap();

    let records: Vec<String> = {
        let conn = s.hub.conn();
        let mut query = conn
            .prepare(
                "SELECT command || input_json || rule FROM permission_requests
                 UNION ALL SELECT body FROM messages WHERE kind = 'event'",
            )
            .unwrap();
        let rows = query.query_map([], |row| row.get(0)).unwrap();
        rows.map(Result::unwrap).collect()
    };
    let records = records.join("\n");
    assert!(records.contains("skill_id"), "{records}");
    assert!(!records.contains("private-"), "{records}");
    assert!(!records.contains(&s.agent.key), "{records}");
}
