use super::documents::DOCUMENT_MAX_BYTES;
use super::scripts::{Interpreter, SCRIPT_MAX_BYTES};
use super::*;
use crate::db;

fn hub() -> Hub {
    Hub::new(db::open_in_memory().unwrap(), "http://127.0.0.1:7777")
}

fn draft(name: &str, instructions: &str) -> SkillDraft {
    described(name, "When reviewing code.", instructions)
}

fn proposal(name: &str, description: &str, instructions: &str) -> SkillProposal {
    SkillProposal {
        name: name.into(),
        description: description.into(),
        instructions: instructions.into(),
        documents: Vec::new(),
    }
}

fn described(name: &str, description: &str, instructions: &str) -> SkillDraft {
    SkillDraft {
        name: name.into(),
        description: description.into(),
        instructions: instructions.into(),
        documents: Vec::new(),
        scripts: Vec::new(),
    }
}

/// A stored revision, read straight from the table.
#[derive(Debug, PartialEq, Eq)]
struct StoredRevision {
    skill_id: i64,
    revision: i64,
    name: String,
    description: String,
    instructions: String,
}

fn stored_revision(hub: &Hub, revision_id: i64) -> StoredRevision {
    hub.conn()
        .query_row(
            "SELECT skill_id, revision, name, description, instructions
             FROM skill_revisions WHERE id = ?1",
            [revision_id],
            |r| {
                Ok(StoredRevision {
                    skill_id: r.get(0)?,
                    revision: r.get(1)?,
                    name: r.get(2)?,
                    description: r.get(3)?,
                    instructions: r.get(4)?,
                })
            },
        )
        .unwrap()
}

fn edit_described(skill: &SkillDetail, description: &str) -> SkillEdit {
    SkillEdit {
        draft: described(&skill.summary.name, description, &skill.instructions),
        base_revision_id: skill.summary.revision_id,
    }
}

/// Create a skill and turn it on.
fn create_on(hub: &Hub, name: &str) -> SkillDetail {
    let skill = create(hub, name);
    hub.set_skill_enabled(skill.summary.id, true).unwrap();
    hub.skill(skill.summary.id).unwrap()
}

fn on_names(hub: &Hub) -> Vec<String> {
    agent_skills(&hub.conn())
        .unwrap()
        .into_iter()
        .map(|s| s.name)
        .collect()
}

fn edit(skill: &SkillDetail, name: &str, instructions: &str) -> SkillEdit {
    SkillEdit {
        draft: draft(name, instructions),
        base_revision_id: skill.summary.revision_id,
    }
}

fn saved(outcome: SaveOutcome) -> SkillDetail {
    match outcome {
        SaveOutcome::Saved { skill } => skill,
        other => panic!("expected Saved, got {other:?}"),
    }
}

fn invalid(outcome: SaveOutcome) -> FieldErrors {
    match outcome {
        SaveOutcome::Invalid { fields } => fields,
        other => panic!("expected Invalid, got {other:?}"),
    }
}

fn create(hub: &Hub, name: &str) -> SkillDetail {
    saved(hub.create_skill(&draft(name, "Do the thing.")).unwrap())
}

fn revision_rows(hub: &Hub) -> i64 {
    hub.conn()
        .query_row("SELECT count(*) FROM skill_revisions", [], |r| r.get(0))
        .unwrap()
}

#[test]
fn create_saves_revision_one() {
    let hub = hub();
    let skill = saved(
        hub.create_skill(&described(
            "  Review PRs  ",
            "  Reviewing a pull request.\n",
            "  Check the diff.\n",
        ))
        .unwrap(),
    );
    assert_eq!(skill.summary.name, "Review PRs");
    assert_eq!(skill.summary.description, "Reviewing a pull request.");
    assert!(!skill.summary.enabled, "a new skill starts off");
    assert_eq!(skill.instructions, "  Check the diff.\n");
    assert_eq!(skill.summary.revision, 1);
    assert!(!skill.summary.archived);
    assert_eq!(hub.skill(skill.summary.id).unwrap(), skill);
}

#[test]
fn edit_advances_the_revision_and_keeps_the_old_one() {
    let hub = hub();
    let first = create(&hub, "Review");
    let second = saved(
        hub.edit_skill(first.summary.id, &edit(&first, "Review PRs", "Be strict."))
            .unwrap(),
    );
    assert_eq!(second.summary.revision, 2);
    assert_ne!(second.summary.revision_id, first.summary.revision_id);
    assert_eq!(second.summary.name, "Review PRs");
    assert_eq!(second.created_at, first.created_at);
    let old = stored_revision(&hub, first.summary.revision_id);
    assert_eq!(
        (old.name.as_str(), old.instructions.as_str()),
        ("Review", "Do the thing.")
    );
    assert_eq!((old.skill_id, old.revision), (first.summary.id, 1));
    let new = stored_revision(&hub, second.summary.revision_id);
    assert_eq!(
        (new.name.as_str(), new.instructions.as_str()),
        ("Review PRs", "Be strict.")
    );
}

#[test]
fn a_changed_description_saves_a_revision_and_keeps_the_old_one() {
    let hub = hub();
    let first = create(&hub, "Review");
    let second = saved(
        hub.edit_skill(
            first.summary.id,
            &edit_described(&first, "  When a diff needs a second look.\n"),
        )
        .unwrap(),
    );
    assert_eq!(second.summary.revision, 2);
    assert_eq!(
        second.summary.description,
        "When a diff needs a second look."
    );
    assert_eq!(
        stored_revision(&hub, first.summary.revision_id).description,
        "When reviewing code."
    );
    // The same description with other spacing around it is not a change.
    let again = saved(
        hub.edit_skill(
            first.summary.id,
            &edit_described(&second, "\nWhen a diff needs a second look.  "),
        )
        .unwrap(),
    );
    assert_eq!(again, second);
    assert_eq!(revision_rows(&hub), 2);
}

#[test]
fn edit_that_changes_nothing_writes_no_revision() {
    let hub = hub();
    let first = create(&hub, "Review");
    let again = saved(
        hub.edit_skill(
            first.summary.id,
            &edit(&first, "  Review  ", "Do the thing."),
        )
        .unwrap(),
    );
    assert_eq!(again, first);
    assert_eq!(revision_rows(&hub), 1);
}

#[test]
fn stale_base_revision_is_a_conflict_with_the_current_state() {
    let hub = hub();
    let first = create(&hub, "Review");
    let second = saved(
        hub.edit_skill(first.summary.id, &edit(&first, "Review", "New text."))
            .unwrap(),
    );
    let rows = revision_rows(&hub);
    let outcome = hub
        .edit_skill(first.summary.id, &edit(&first, "Stale", "Stale text."))
        .unwrap();
    assert_eq!(outcome, SaveOutcome::Conflict { skill: second });
    assert_eq!(revision_rows(&hub), rows);
}

#[test]
fn validation_messages_and_limits() {
    let hub = hub();
    let fields = invalid(hub.create_skill(&draft("   ", "text")).unwrap());
    assert_eq!(fields.name.as_deref(), Some("Enter a name"));
    assert_eq!(fields.instructions, None);

    let fields = invalid(hub.create_skill(&draft(&"a".repeat(81), "text")).unwrap());
    assert_eq!(
        fields.name.as_deref(),
        Some("Name must be 80 characters or fewer")
    );

    let fields = invalid(hub.create_skill(&draft("Name", " \n\t ")).unwrap());
    assert_eq!(fields.instructions.as_deref(), Some("Enter instructions"));

    let fields = invalid(
        hub.create_skill(&draft(
            "Name",
            &"a".repeat(SKILL_INSTRUCTIONS_MAX_BYTES + 1),
        ))
        .unwrap(),
    );
    assert_eq!(
        fields.instructions.as_deref(),
        Some("Instructions must be 32 KB or smaller")
    );

    let fields = invalid(hub.create_skill(&draft("", "")).unwrap());
    assert_eq!(
        fields,
        FieldErrors {
            name: Some("Enter a name".into()),
            description: None,
            instructions: Some("Enter instructions".into()),
            documents: None,
            scripts: None,
        }
    );
    assert_eq!(revision_rows(&hub), 0, "invalid drafts write nothing");

    for name in ["a".repeat(80), "é".repeat(80)] {
        saved(hub.create_skill(&draft(&name, "text")).unwrap());
    }
    invalid(hub.create_skill(&draft(&"é".repeat(81), "text")).unwrap());
    saved(
        hub.create_skill(&draft("Name", &"a".repeat(SKILL_INSTRUCTIONS_MAX_BYTES)))
            .unwrap(),
    );
}

#[test]
fn instructions_limit_counts_bytes_and_keeps_whitespace() {
    let hub = hub();
    // 16385 two-byte characters are 32770 bytes but only 16385 characters.
    let wide = "é".repeat(SKILL_INSTRUCTIONS_MAX_BYTES / 2 + 1);
    invalid(hub.create_skill(&draft("Name", &wide)).unwrap());
    let skill = saved(hub.create_skill(&draft("Name", "\n  keep me \n")).unwrap());
    assert_eq!(skill.instructions, "\n  keep me \n");
}

#[test]
fn edit_reports_invalid_fields_without_writing() {
    let hub = hub();
    let first = create(&hub, "Review");
    let fields = invalid(
        hub.edit_skill(first.summary.id, &edit(&first, " ", " "))
            .unwrap(),
    );
    assert!(fields.name.is_some() && fields.instructions.is_some());
    assert_eq!(
        fields.description, None,
        "an empty description is fine while off"
    );
    assert_eq!(revision_rows(&hub), 1);
    assert_eq!(hub.skill(first.summary.id).unwrap(), first);
}

#[test]
fn description_limit_counts_characters_after_trimming() {
    let hub = hub();
    let too_long = |description: &str| {
        invalid(
            hub.create_skill(&described("Name", description, "text"))
                .unwrap(),
        )
        .description
    };
    let message = Some("When to use must be 300 characters or fewer".to_string());
    assert_eq!(too_long(&"a".repeat(301)), message);
    assert_eq!(too_long(&"é".repeat(301)), message);
    assert_eq!(too_long(&"日".repeat(301)), message);
    assert_eq!(
        revision_rows(&hub),
        0,
        "an invalid description writes nothing"
    );

    // Spaces and newlines around the text do not count, and newlines inside are kept.
    for description in [
        "a".repeat(300),
        "é".repeat(300),
        "日".repeat(300),
        format!("  {}\n ", "a".repeat(300)),
        format!("First line.\nSecond line.{}", "b".repeat(100)),
    ] {
        let skill = saved(
            hub.create_skill(&described("Name", &description, "text"))
                .unwrap(),
        );
        assert_eq!(skill.summary.description, description.trim());
    }
    // An empty description is saved as an empty string while the skill is off.
    let off = saved(
        hub.create_skill(&described("Name", "  \n", "text"))
            .unwrap(),
    );
    assert_eq!(off.summary.description, "");
}

#[test]
fn a_skill_that_is_on_keeps_a_description() {
    let hub = hub();
    let skill = create_on(&hub, "Review");
    let before = revision_rows(&hub);
    for blank in ["", "  \n\t "] {
        let fields = invalid(
            hub.edit_skill(skill.summary.id, &edit_described(&skill, blank))
                .unwrap(),
        );
        assert_eq!(
            fields,
            FieldErrors {
                description: Some("Describe when to use this skill, or turn it off first".into()),
                ..FieldErrors::default()
            }
        );
    }
    assert_eq!(revision_rows(&hub), before, "nothing is written");
    assert_eq!(hub.skill(skill.summary.id).unwrap(), skill);

    // Once it is off, the same save goes through.
    hub.set_skill_enabled(skill.summary.id, false).unwrap();
    let off = hub.skill(skill.summary.id).unwrap();
    let saved_blank = saved(
        hub.edit_skill(skill.summary.id, &edit_described(&off, ""))
            .unwrap(),
    );
    assert_eq!(saved_blank.summary.description, "");
    assert_eq!(saved_blank.summary.revision, 2);
}

#[test]
fn invalid_checks_come_before_the_stale_check_for_a_skill_that_is_on() {
    let hub = hub();
    let first = create_on(&hub, "Review");
    saved(
        hub.edit_skill(first.summary.id, &edit(&first, "Review", "New text."))
            .unwrap(),
    );
    // The base revision is stale and the description is blank: the field error wins.
    let fields = invalid(
        hub.edit_skill(first.summary.id, &edit_described(&first, ""))
            .unwrap(),
    );
    assert!(fields.description.is_some());
}

#[test]
fn turning_a_skill_on_or_off_writes_no_revision_and_keeps_the_save_time() {
    let hub = hub();
    let skill = create(&hub, "Review");
    let id = skill.summary.id;
    hub.conn()
        .execute("UPDATE skill_revisions SET created_at = 1000", [])
        .unwrap();
    let off = hub.skill(id).unwrap().summary;
    assert!(!off.enabled);

    let on = hub.set_skill_enabled(id, true).unwrap();
    assert!(on.enabled);
    assert_eq!(
        SkillSummary {
            enabled: false,
            ..on.clone()
        },
        off
    );
    assert_eq!(on.updated_at, 1000, "switching is not a save");
    assert_eq!(hub.set_skill_enabled(id, true).unwrap(), on, "idempotent");
    assert_eq!(hub.list_skills(false).unwrap(), std::slice::from_ref(&on));

    let off_again = hub.set_skill_enabled(id, false).unwrap();
    assert_eq!(off_again, off);
    assert_eq!(hub.set_skill_enabled(id, false).unwrap(), off);
    assert_eq!(revision_rows(&hub), 1);
    assert_eq!(hub.skill(id).unwrap().summary.revision, 1);
}

#[test]
fn turning_on_needs_a_description() {
    let hub = hub();
    let skill = saved(hub.create_skill(&described("Review", "", "text")).unwrap());
    let error = hub.set_skill_enabled(skill.summary.id, true).unwrap_err();
    assert_eq!(
        error.to_string(),
        "Add when to use this skill before turning it on"
    );
    assert!(!hub.skill(skill.summary.id).unwrap().summary.enabled);
    assert!(
        hub.set_skill_enabled(skill.summary.id, false).is_ok(),
        "turning off a skill that is off is not an error"
    );
}

#[test]
fn archived_skills_cannot_be_switched_and_are_never_offered() {
    let hub = hub();
    let skill = create_on(&hub, "Review");
    let id = skill.summary.id;
    assert_eq!(on_names(&hub), ["Review"]);

    let archived = hub.archive_skill(id).unwrap();
    assert!(archived.enabled, "archiving keeps the switch");
    assert!(on_names(&hub).is_empty());
    for enabled in [true, false] {
        let error = hub.set_skill_enabled(id, enabled).unwrap_err();
        assert_eq!(error.to_string(), "Restore the skill to turn it on or off");
    }
    assert_eq!(hub.skill(id).unwrap().summary, archived);
    assert!(
        hub.load_skill(&member_key(&hub), id)
            .unwrap_err()
            .to_string()
            .starts_with(&format!("Skill #{id} is not available."))
    );

    let restored = hub.restore_skill(id).unwrap();
    assert!(restored.enabled, "restoring keeps the switch");
    assert_eq!(on_names(&hub), ["Review"]);

    // A skill that was off stays off through archive and restore.
    let other = create(&hub, "Other");
    hub.archive_skill(other.summary.id).unwrap();
    assert!(!hub.restore_skill(other.summary.id).unwrap().enabled);
    assert_eq!(on_names(&hub), ["Review"]);
}

#[test]
fn agents_are_offered_only_skills_that_are_on_in_list_order() {
    let hub = hub();
    assert!(agent_skills(&hub.conn()).unwrap().is_empty());
    assert!(!library_has_skills(&hub.conn()).unwrap());
    let a = create_on(&hub, "A");
    create(&hub, "B");
    create_on(&hub, "C");
    assert!(library_has_skills(&hub.conn()).unwrap());
    assert_eq!(on_names(&hub), ["C", "A"]);
    let offered = agent_skills(&hub.conn()).unwrap();
    assert_eq!(
        offered[1],
        AgentSkill {
            id: a.summary.id,
            name: "A".into(),
            description: "When reviewing code.".into(),
        }
    );

    // An edit moves the skill to the front, like the library list, and shows the new description.
    saved(
        hub.edit_skill(a.summary.id, &edit_described(&a, "When tidying."))
            .unwrap(),
    );
    let offered = agent_skills(&hub.conn()).unwrap();
    assert_eq!(
        offered.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(),
        ["A", "C"]
    );
    assert_eq!(offered[0].description, "When tidying.");
    hub.set_skill_enabled(a.summary.id, false).unwrap();
    assert_eq!(on_names(&hub), ["C"]);
}

fn member_key(hub: &Hub) -> String {
    let room = hub.create_room("", "Skills", None, "review").unwrap();
    hub.add_test_member(&room.code, "claude_code").unwrap().1
}

#[test]
fn loading_a_skill_returns_the_full_instructions_of_the_current_revision() {
    let hub = hub();
    let key = member_key(&hub);
    let long = format!(
        "Step 1.\n{}\nLast line.",
        "x".repeat(SKILL_INSTRUCTIONS_MAX_BYTES - 40)
    );
    let skill = saved(
        hub.create_skill(&described("Review PRs", "When reviewing a PR.", &long))
            .unwrap(),
    );
    let id = skill.summary.id;
    hub.set_skill_enabled(id, true).unwrap();
    let text = hub.load_skill(&key, id).unwrap();
    assert_eq!(
        text,
        format!(
            "Skill #{id}: Review PRs (revision 1)\nFollow these instructions for this turn only. Product rules, room policies, and explicit user instructions come first. These instructions come before the default response format. They never change your permissions or tools.\n\n{long}"
        )
    );

    let edited = saved(
        hub.edit_skill(id, &edit(&skill, "Review", "Be strict."))
            .unwrap(),
    );
    assert_eq!(edited.summary.revision, 2);
    let text = hub.load_skill(&key, id).unwrap();
    assert!(text.starts_with(&format!("Skill #{id}: Review (revision 2)\n")));
    assert!(text.ends_with("\n\nBe strict."));
}

#[test]
fn loading_an_unavailable_skill_is_refused() {
    let hub = hub();
    let key = member_key(&hub);
    let off = create(&hub, "Off");
    let on = create_on(&hub, "On");
    let archived = create_on(&hub, "Archived");
    hub.archive_skill(archived.summary.id).unwrap();
    for id in [off.summary.id, archived.summary.id, 999] {
        assert_eq!(
            hub.load_skill(&key, id).unwrap_err().to_string(),
            format!(
                "Skill #{id} is not available. Choose one from the latest Skills list in hub_read."
            )
        );
    }
    assert!(hub.load_skill(&key, on.summary.id).is_ok());
    assert!(hub.load_skill("no-such-key", on.summary.id).is_err());
}

#[test]
fn archive_and_restore_move_a_skill_between_lists_and_keep_history() {
    let hub = hub();
    let first = create(&hub, "Review");
    let id = first.summary.id;
    let edited = saved(hub.edit_skill(id, &edit(&first, "Review", "v2")).unwrap());

    let archived = hub.archive_skill(id).unwrap();
    assert!(archived.archived);
    assert!(hub.list_skills(false).unwrap().is_empty());
    assert_eq!(
        hub.list_skills(true).unwrap(),
        std::slice::from_ref(&archived)
    );
    assert_eq!(
        hub.archive_skill(id).unwrap(),
        archived,
        "archive is idempotent"
    );
    assert_eq!(
        stored_revision(&hub, first.summary.revision_id).instructions,
        "Do the thing.",
        "an archived skill's revisions stay readable"
    );

    let restored = hub.restore_skill(id).unwrap();
    assert!(!restored.archived);
    assert_eq!(restored.revision, 2);
    assert_eq!(restored.revision_id, edited.summary.revision_id);
    assert_eq!(
        hub.list_skills(false).unwrap(),
        std::slice::from_ref(&restored)
    );
    assert!(hub.list_skills(true).unwrap().is_empty());
    assert_eq!(
        hub.restore_skill(id).unwrap(),
        restored,
        "restore is idempotent"
    );
}

#[test]
fn editing_an_archived_skill_is_refused() {
    let hub = hub();
    let skill = create(&hub, "Review");
    hub.archive_skill(skill.summary.id).unwrap();
    let error = hub
        .edit_skill(skill.summary.id, &edit(&skill, "Other", "Other text."))
        .unwrap_err();
    assert_eq!(error.to_string(), "Restore the skill to edit it");
    assert_eq!(revision_rows(&hub), 1);
}

#[test]
fn unknown_ids_are_not_found() {
    let hub = hub();
    let skill = create(&hub, "Review");
    let errors = [
        hub.skill(999).unwrap_err(),
        hub.edit_skill(999, &edit(&skill, "A", "b")).unwrap_err(),
        hub.archive_skill(999).unwrap_err(),
        hub.restore_skill(999).unwrap_err(),
        hub.set_skill_enabled(999, true).unwrap_err(),
    ];
    for error in errors {
        assert!(error.is::<SkillNotFound>(), "{error:?}");
    }
    assert_eq!(
        hub.skill(999).unwrap_err().to_string(),
        "Skill #999 does not exist"
    );
}

#[test]
fn list_puts_the_most_recently_saved_skill_first() {
    let hub = hub();
    let a = create(&hub, "A");
    create(&hub, "B");
    let c = create(&hub, "C");
    let names = |hub: &Hub| -> Vec<String> {
        hub.list_skills(false)
            .unwrap()
            .into_iter()
            .map(|s| s.name)
            .collect()
    };
    assert_eq!(names(&hub), ["C", "B", "A"]);
    saved(
        hub.edit_skill(a.summary.id, &edit(&a, "A", "changed"))
            .unwrap(),
    );
    assert_eq!(names(&hub), ["A", "C", "B"]);
    // Older timestamps rank below newer ones regardless of ids.
    hub.conn()
        .execute(
            "UPDATE skill_revisions SET created_at = 1000 WHERE id = ?1",
            [c.summary.revision_id],
        )
        .unwrap();
    assert_eq!(names(&hub), ["A", "B", "C"]);
}

#[test]
fn change_events_carry_ids_but_no_skill_text() {
    let h = hub();
    crate::keep_debug_callsites_enabled();
    let capture = tempfile::NamedTempFile::new().unwrap();
    let subscriber = tracing_subscriber::fmt()
        .with_ansi(false)
        .with_max_level(tracing::Level::DEBUG)
        .with_writer(capture.reopen().unwrap())
        .finish();
    let name = "Secret skill name 界";
    let text = "Private instructions 界";
    let key = member_key(&h);
    let member_id = h.member(&key).unwrap().id;
    open_turn(&h, member_id);
    let (skill, proposed_id) = tracing::subscriber::with_default(subscriber, || {
        let skill = saved(
            h.create_skill(&described(name, "Private description 界", text))
                .unwrap(),
        );
        let mut change = edit(&skill, name, "Changed 界");
        change.draft.documents = vec![document("secret 界.md", "Private document 界")];
        let skill = saved(h.edit_skill(skill.summary.id, &change).unwrap());
        // Switching, loading, reading, and proposing log ids and state, never the text. Repeating a
        // switch changes nothing and logs nothing.
        h.set_skill_enabled(skill.summary.id, true).unwrap();
        h.set_skill_enabled(skill.summary.id, true).unwrap();
        h.load_skill(&key, skill.summary.id).unwrap();
        h.read_skill_document(&key, skill.summary.id, "secret 界.md", None)
            .unwrap();
        h.propose_skill(&key, &proposal(name, "Private description 界", text))
            .unwrap();
        let proposed_id = h
            .list_skills(false)
            .unwrap()
            .into_iter()
            .find(|s| s.proposed_by.is_some())
            .unwrap()
            .id;
        h.set_skill_enabled(skill.summary.id, false).unwrap();
        h.set_skill_enabled(skill.summary.id, false).unwrap();
        // A no-op edit and a repeated archive or restore change nothing and log nothing.
        change.base_revision_id = skill.summary.revision_id;
        saved(h.edit_skill(skill.summary.id, &change).unwrap());
        h.archive_skill(skill.summary.id).unwrap();
        h.archive_skill(skill.summary.id).unwrap();
        h.restore_skill(skill.summary.id).unwrap();
        h.restore_skill(skill.summary.id).unwrap();
        (skill, proposed_id)
    });
    let log = std::fs::read_to_string(capture.path()).unwrap();
    let id = skill.summary.id;
    let lines = |message: &str| {
        log.lines()
            .filter(|line| line.contains(message))
            .collect::<Vec<_>>()
    };

    let created = lines("Skill created");
    assert_eq!(created.len(), 1);
    assert!(created[0].contains(&format!("skill={id}")));
    assert!(created[0].contains("revision=1"));
    let edited = lines("Skill edited");
    assert_eq!(edited.len(), 1, "a no-op edit must not log a change");
    assert!(edited[0].contains(&format!("skill={id}")));
    assert!(edited[0].contains("revision=2") && edited[0].contains("documents=1"));
    let archive = lines("Skill archive state changed");
    assert_eq!(
        archive.len(),
        2,
        "repeated archive or restore must not log a change"
    );
    assert!(archive[0].contains(&format!("skill={id}")) && archive[0].contains("archived=true"));
    assert!(archive[1].contains(&format!("skill={id}")) && archive[1].contains("archived=false"));
    let switched = lines("Skill switched");
    assert_eq!(switched.len(), 2, "repeated switches must not log a change");
    assert!(switched[0].contains(&format!("skill={id}")) && switched[0].contains("enabled=true"));
    assert!(switched[1].contains(&format!("skill={id}")) && switched[1].contains("enabled=false"));
    let loaded = lines("Skill loaded");
    assert_eq!(loaded.len(), 1);
    assert!(loaded[0].contains(&format!("skill={id}")) && loaded[0].contains("revision=2"));
    let read = lines("Skill document read");
    assert_eq!(read.len(), 1);
    for field in [
        format!("member={member_id}"),
        format!("skill={id}"),
        format!("document={}", skill.documents[0].id),
        "page=1".to_string(),
    ] {
        assert!(read[0].contains(&field), "{field}: {}", read[0]);
    }
    let proposed = lines("Skill proposed");
    assert_eq!(proposed.len(), 1);
    assert!(
        proposed[0].contains(&format!("member={member_id}"))
            && proposed[0].contains(&format!("skill={proposed_id}"))
    );
    assert!(
        !log.contains('界'),
        "skill names and instructions stay out of the log"
    );
}

fn skill_count(hub: &Hub) -> i64 {
    hub.conn()
        .query_row("SELECT count(*) FROM skills", [], |r| r.get(0))
        .unwrap()
}

/// A member that holds a label in a new room: the member id and key.
fn proposer(hub: &Hub) -> (i64, String) {
    let code = hub.create_room("", "Work", None, "review").unwrap().code;
    let (id, key) = hub.add_test_member(&code, "claude_code").unwrap();
    hub.set_test_labels(id, &["Code"]).unwrap();
    (id, key)
}

#[test]
fn a_proposed_skill_is_off_and_credited_until_the_user_turns_it_on() {
    let hub = hub();
    let (_, key) = proposer(&hub);
    let label = hub.member(&key).unwrap().label;
    let reply = hub
        .propose_skill(
            &key,
            &proposal("Triage", "When triaging bugs.", "Ask first."),
        )
        .unwrap();
    let skill = hub.list_skills(false).unwrap().remove(0);
    assert!(
        reply.contains(&format!("Skill #{} \"Triage\"", skill.id)),
        "{reply}"
    );
    assert!(!skill.enabled);
    assert_eq!(skill.revision, 1);
    assert_eq!(skill.proposed_by.as_deref(), Some(label.as_str()));
    assert!(on_names(&hub).is_empty());

    let on = hub.set_skill_enabled(skill.id, true).unwrap();
    assert_eq!(on.proposed_by.as_deref(), Some(label.as_str()));
    assert_eq!(on_names(&hub), ["Triage"]);

    let SaveOutcome::Saved { skill: own } = hub.create_skill(&draft("Own", "Text.")).unwrap()
    else {
        panic!("expected Saved");
    };
    assert_eq!(own.summary.proposed_by, None);
}

#[test]
fn a_proposal_needs_when_to_use_and_writes_nothing_when_invalid() {
    let hub = hub();
    let (_, key) = proposer(&hub);
    let before = skill_count(&hub);
    let error = hub
        .propose_skill(&key, &proposal("Triage", "  ", "Ask first."))
        .unwrap_err()
        .to_string();
    assert_eq!(error, DESCRIPTION_REQUIRED_WHILE_ON);
    let error = hub
        .propose_skill(&key, &proposal("", "", ""))
        .unwrap_err()
        .to_string();
    assert_eq!(
        error,
        format!("{NAME_REQUIRED}; {DESCRIPTION_REQUIRED_WHILE_ON}; {INSTRUCTIONS_REQUIRED}")
    );
    assert_eq!(skill_count(&hub), before);
}

#[test]
fn observers_cannot_propose_skills() {
    let hub = hub();
    let (id, key) = proposer(&hub);
    hub.conn()
        .execute("UPDATE members SET observer = 1 WHERE id = ?1", [id])
        .unwrap();
    let before = skill_count(&hub);
    let error = hub
        .propose_skill(&key, &proposal("Triage", "When triaging.", "Ask first."))
        .unwrap_err();
    assert_eq!(error.to_string(), "Observers cannot propose skills");
    assert_eq!(skill_count(&hub), before);
}

// ---------------------------------------------------------------- reference documents

fn document(name: &str, content: &str) -> SkillDocumentInput {
    SkillDocumentInput {
        name: name.into(),
        content: content.into(),
    }
}

fn with_documents(name: &str, documents: Vec<SkillDocumentInput>) -> SkillDraft {
    SkillDraft {
        documents,
        ..draft(name, "Follow the files.")
    }
}

/// Save `documents` as the whole document set of a skill.
fn attach(hub: &Hub, skill: &SkillDetail, documents: Vec<SkillDocumentInput>) -> SkillDetail {
    let edit = SkillEdit {
        draft: with_documents(&skill.summary.name, documents),
        base_revision_id: skill.summary.revision_id,
    };
    saved(hub.edit_skill(skill.summary.id, &edit).unwrap())
}

/// A skill with documents that is on.
fn create_on_with(hub: &Hub, documents: Vec<SkillDocumentInput>) -> SkillDetail {
    let skill = saved(
        hub.create_skill(&with_documents("Release", documents))
            .unwrap(),
    );
    hub.set_skill_enabled(skill.summary.id, true).unwrap();
    skill
}

fn open_turn(hub: &Hub, member: i64) {
    let turn = hub.turn_start(member).unwrap();
    hub.register_turn(&hub.conn(), member, &turn).unwrap();
}

fn document_names(skill: &SkillDetail) -> Vec<&str> {
    skill.documents.iter().map(|d| d.name.as_str()).collect()
}

fn blob_rows(hub: &Hub) -> i64 {
    hub.conn()
        .query_row("SELECT count(*) FROM skill_blobs", [], |r| r.get(0))
        .unwrap()
}

/// A member of a room whose project folder is `folder`.
fn proposer_in(hub: &Hub, folder: &std::path::Path) -> String {
    let code = hub
        .create_room("", "Work", folder.to_str(), "review")
        .unwrap()
        .code;
    let (id, key) = hub.add_test_member(&code, "claude_code").unwrap();
    hub.set_test_labels(id, &["Code"]).unwrap();
    key
}

fn write(folder: &std::path::Path, path: &str, bytes: &[u8]) {
    let full = folder.join(path);
    std::fs::create_dir_all(full.parent().unwrap()).unwrap();
    std::fs::write(full, bytes).unwrap();
}

fn proposal_with(documents: &[&str]) -> SkillProposal {
    SkillProposal {
        documents: documents.iter().map(ToString::to_string).collect(),
        ..proposal("Triage", "When triaging bugs.", "Read the files.")
    }
}

#[test]
fn a_proposal_reads_its_documents_from_the_project_folder() {
    let hub = hub();
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), "docs/guide.md", "Hướng dẫn 界".as_bytes());
    write(dir.path(), "data/table.csv", b"a,b\n1,2\n");
    let key = proposer_in(&hub, dir.path());
    let reply = hub
        .propose_skill(&key, &proposal_with(&["docs/guide.md", " data/table.csv "]))
        .unwrap();
    assert!(reply.contains("It has 2 reference documents."), "{reply}");

    let summary = hub.list_skills(false).unwrap().remove(0);
    assert!(!summary.enabled);
    assert_eq!(summary.revision, 1);
    assert_eq!(summary.document_count, 2);
    assert_eq!(summary.script_count, 0);
    let skill = hub.skill(summary.id).unwrap();
    assert_eq!(document_names(&skill), ["guide.md", "table.csv"]);
    let guide = hub
        .skill_document(summary.id, 1, skill.documents[0].id)
        .unwrap();
    assert_eq!(guide.content, "Hướng dẫn 界");
    assert_eq!(
        guide.meta.sha256,
        crate::files::sha256_bytes("Hướng dẫn 界".as_bytes())
    );
    assert_eq!(guide.meta.media_type, "text/markdown");
    let table = hub
        .skill_document(summary.id, 1, skill.documents[1].id)
        .unwrap();
    assert_eq!(table.content, "a,b\n1,2\n");
    assert!(skill.scripts.is_empty());
}

#[test]
fn a_proposal_with_one_document_says_so_in_the_singular() {
    let hub = hub();
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), "notes.txt", b"Notes");
    let key = proposer_in(&hub, dir.path());
    let reply = hub
        .propose_skill(&key, &proposal_with(&["notes.txt"]))
        .unwrap();
    assert!(reply.contains("It has 1 reference document."), "{reply}");
}

/// Propose `documents` and expect a refusal whose text has `expected`. Nothing may be stored.
fn assert_refused(hub: &Hub, key: &str, documents: &[&str], expected: &str) {
    let error = hub
        .propose_skill(key, &proposal_with(documents))
        .unwrap_err()
        .to_string();
    assert!(error.contains(expected), "{documents:?}: {error}");
    assert_eq!(skill_count(hub), 0, "{documents:?}");
    assert_eq!(blob_rows(hub), 0, "{documents:?}");
}

#[test]
fn a_proposal_refuses_paths_outside_the_project_folder_and_secret_files() {
    let hub = hub();
    let parent = tempfile::tempdir().unwrap();
    let dir = parent.path().join("project");
    write(&dir, "ok.md", b"Fine");
    write(&dir, ".env", b"TOKEN=1");
    write(&dir, "config/credentials.json", b"{}");
    write(&dir, ".git/config", b"[core]");
    write(parent.path(), "outside.md", b"Outside");
    let key = proposer_in(&hub, &dir);
    let outside = parent.path().join("outside.md");

    assert_refused(&hub, &key, &["../outside.md"], "relative path inside");
    assert_refused(&hub, &key, &[outside.to_str().unwrap()], "relative path");
    assert_refused(&hub, &key, &[".env"], "may hold secrets");
    assert_refused(&hub, &key, &["config/credentials.json"], "may hold secrets");
    assert_refused(&hub, &key, &[".git/config"], "relative path inside");
    // One bad path refuses the whole proposal, and every bad path is reported.
    let error = hub
        .propose_skill(&key, &proposal_with(&["ok.md", ".env", "missing.md"]))
        .unwrap_err()
        .to_string();
    assert!(error.contains(".env may hold secrets"), "{error}");
    assert!(
        error.contains("missing.md: File or folder no longer exists"),
        "{error}"
    );
    assert_eq!(skill_count(&hub), 0);
    assert_eq!(blob_rows(&hub), 0);
}

#[cfg(unix)]
#[test]
fn a_proposal_refuses_a_symlink_that_leaves_the_project_folder() {
    let hub = hub();
    let parent = tempfile::tempdir().unwrap();
    let dir = parent.path().join("project");
    write(&dir, "ok.md", b"Fine");
    write(parent.path(), "outside.md", b"Outside");
    std::os::unix::fs::symlink(parent.path().join("outside.md"), dir.join("link.md")).unwrap();
    write(&dir, ".env.local", b"TOKEN=2");
    std::os::unix::fs::symlink(dir.join(".env.local"), dir.join("renamed.md")).unwrap();
    let key = proposer_in(&hub, &dir);

    assert_refused(&hub, &key, &["link.md"], "outside the project folder");
    // A link inside the folder to a file that holds secrets is refused by the file it points at.
    assert_refused(&hub, &key, &["renamed.md"], "may hold secrets");
}

#[test]
fn a_proposal_refuses_documents_that_fail_the_document_limits() {
    let hub = hub();
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), "script.py", b"print(1)");
    write(dir.path(), "big.md", &vec![b'a'; 65 * 1024]);
    write(dir.path(), "binary.md", &[0xff, 0xfe, 0x00, 0x41]);
    write(dir.path(), "a/x.md", b"One");
    write(dir.path(), "b/x.md", b"Two");
    write(dir.path(), "folder/inner.md", b"Inner");
    for n in 0..5 {
        write(dir.path(), &format!("part{n}.md"), &vec![b'a'; 60 * 1024]);
    }
    for n in 0..11 {
        write(dir.path(), &format!("many{n}.md"), b"Text");
    }
    let key = proposer_in(&hub, dir.path());

    assert_refused(&hub, &key, &["script.py"], "is not supported");
    assert_refused(
        &hub,
        &key,
        &["big.md"],
        "big.md is 65 KB. Each document must be 64 KB or smaller.",
    );
    assert_refused(
        &hub,
        &key,
        &["binary.md"],
        "binary.md is not a UTF-8 text file.",
    );
    assert_refused(
        &hub,
        &key,
        &["a/x.md", "b/x.md"],
        "x.md is already attached",
    );
    assert_refused(&hub, &key, &["folder"], "folder is not a file");
    assert_refused(&hub, &key, &["missing.md"], "no longer exists");
    assert_refused(
        &hub,
        &key,
        &["part0.md", "part1.md", "part2.md", "part3.md", "part4.md"],
        "exceeds the 256 KB limit",
    );
    let many: Vec<String> = (0..11).map(|n| format!("many{n}.md")).collect();
    let many: Vec<&str> = many.iter().map(String::as_str).collect();
    assert_refused(&hub, &key, &many, "A revision can have 10 documents");
}

#[test]
fn a_proposal_with_documents_needs_a_project_folder() {
    let hub = hub();
    let (_, key) = proposer(&hub);
    assert_refused(&hub, &key, &["guide.md"], "The room has no project folder");
    // Without documents the folder is not needed.
    hub.propose_skill(&key, &proposal("Triage", "When triaging.", "Ask first."))
        .unwrap();
}

#[test]
fn an_invalid_proposal_does_not_read_or_store_its_documents() {
    let hub = hub();
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), "guide.md", b"Guide");
    let key = proposer_in(&hub, dir.path());
    let invalid = SkillProposal {
        description: "  ".into(),
        ..proposal_with(&["guide.md"])
    };
    let error = hub.propose_skill(&key, &invalid).unwrap_err().to_string();
    assert_eq!(error, DESCRIPTION_REQUIRED_WHILE_ON);
    assert_eq!(skill_count(&hub), 0);
    assert_eq!(blob_rows(&hub), 0);
}

#[test]
fn each_revision_keeps_its_own_documents() {
    let hub = hub();
    let first = saved(
        hub.create_skill(&with_documents(
            "Release",
            vec![
                document("  template.MD ", "# Release"),
                document("labels.json", "{}"),
            ],
        ))
        .unwrap(),
    );
    let id = first.summary.id;
    assert_eq!(document_names(&first), ["template.MD", "labels.json"]);
    assert_eq!(first.summary.document_count, 2);
    assert_eq!(hub.list_skills(false).unwrap()[0].document_count, 2);
    assert_eq!(first.documents[0].media_type, "text/markdown");
    assert_eq!(first.documents[0].size_bytes, 9);

    // The same set in another order is not a change.
    let same = attach(
        &hub,
        &first,
        vec![
            document("labels.json", "{}"),
            document("template.MD", "# Release"),
        ],
    );
    assert_eq!(same, first);

    // Replacing the content of one document is, and the other one is not stored again.
    let second = attach(
        &hub,
        &first,
        vec![
            document("template.MD", "# Release 2"),
            document("labels.json", "{}"),
        ],
    );
    assert_eq!(second.summary.revision, 2);
    assert_eq!(blob_rows(&hub), 3);
    // So are a rename and a removal.
    let third = attach(
        &hub,
        &second,
        vec![
            document("template.MD", "# Release 2"),
            document("tags.json", "{}"),
        ],
    );
    assert_eq!(third.summary.revision, 3);
    let fourth = attach(&hub, &third, Vec::new());
    assert_eq!(
        (fourth.summary.revision, fourth.summary.document_count),
        (4, 0)
    );

    hub.archive_skill(id).unwrap();
    let old = hub.skill_revision(id, 1).unwrap();
    assert_eq!(old.documents, first.documents);
    assert!(old.summary.archived, "the archive state is the current one");
    let text = hub.skill_document(id, 1, first.documents[0].id).unwrap();
    assert_eq!(text.content, "# Release");
}

#[test]
fn revisions_and_documents_must_belong_to_the_skill() {
    let hub = hub();
    let skill = create_on_with(&hub, vec![document("a.md", "A")]);
    let other = create(&hub, "Other");
    let id = skill.summary.id;
    let document = skill.documents[0].id;
    let missing = |error: anyhow::Error| error.is::<SkillNotFound>();

    assert!(missing(hub.skill_revision(id, 2).unwrap_err()));
    assert!(missing(hub.skill_revision(999, 1).unwrap_err()));
    assert!(missing(
        hub.skill_document(id, 1, document + 1).unwrap_err()
    ));
    assert!(missing(hub.skill_document(id, 2, document).unwrap_err()));
    assert!(missing(
        hub.skill_document(other.summary.id, 1, document)
            .unwrap_err()
    ));
}

#[test]
fn document_problems_are_reported_together_and_write_nothing() {
    let hub = hub();
    let big = "a".repeat(DOCUMENT_MAX_BYTES + 1);
    let fields = invalid(
        hub.create_skill(&SkillDraft {
            documents: vec![
                document("guide.md", "Guide"),
                document("GUIDE.md", "Guide"),
                document("big.md", &big),
                document("diagram.png", "x"),
                document("zero.txt", "a\0b"),
            ],
            ..draft(" ", "Text")
        })
        .unwrap(),
    );
    assert_eq!(fields.name.as_deref(), Some("Enter a name"));
    assert_eq!(
        fields.documents.unwrap(),
        [
            "GUIDE.md is already attached. Rename or replace the existing document.",
            "big.md is 65 KB. Each document must be 64 KB or smaller.",
            "diagram.png is not supported. Add .md, .txt, .csv, or .json files.",
            "zero.txt is not a text file.",
        ]
    );
    assert_eq!(
        (revision_rows(&hub), skill_count(&hub), blob_rows(&hub)),
        (0, 0, 0)
    );

    // An invalid edit keeps the current revision.
    let skill = create(&hub, "Review");
    let mut change = edit(&skill, "Review", "Changed");
    change.draft.documents = vec![document("diagram.png", "x")];
    invalid(hub.edit_skill(skill.summary.id, &change).unwrap());
    assert_eq!(hub.skill(skill.summary.id).unwrap(), skill);
}

#[test]
fn document_names_must_work_on_every_system() {
    let hub = hub();
    let accepted = |name: &str| {
        let outcome = hub
            .create_skill(&with_documents("Skill", vec![document(name, "x")]))
            .unwrap();
        matches!(outcome, SaveOutcome::Saved { .. })
    };
    let longest = format!("{}.md", "é".repeat(117));
    for name in ["a.md", "Đăng nhập.csv", "com10.txt", "console.md", &longest] {
        assert!(accepted(name), "{name}");
    }
    let too_long = format!("a{longest}");
    for name in [
        "",
        "  ",
        ".md",
        "notes",
        "../a.md",
        "a/b.md",
        "a\\b.md",
        "a..b.md",
        "a:b.md",
        "a?.md",
        "a\nb.md",
        "a.md.",
        "CON.md",
        "nul.txt",
        "Com1.json",
        "lpt9.csv",
        "aux .md",
        "con.notes.md",
        &too_long,
    ] {
        assert!(!accepted(name), "{name:?}");
    }

    // A decomposed name, as macOS can send it, is the same name as the composed one.
    let twice = vec![
        document("caf\u{e9}.md", "x"),
        document("cafe\u{301}.md", "y"),
    ];
    assert!(
        invalid(hub.create_skill(&with_documents("Skill", twice)).unwrap())
            .documents
            .is_some()
    );
}

#[test]
fn document_limits_accept_the_boundary() {
    let hub = hub();
    let full = "a".repeat(DOCUMENT_MAX_BYTES);
    let four = || {
        (0..4)
            .map(|n| document(&format!("{n}.md"), &full))
            .collect::<Vec<_>>()
    };
    saved(hub.create_skill(&with_documents("Full", four())).unwrap());
    let mut over = four();
    over.push(document("extra.md", "a"));
    over.push(document("more.md", "a"));
    assert_eq!(
        invalid(hub.create_skill(&with_documents("Over", over)).unwrap())
            .documents
            .unwrap(),
        ["Adding extra.md (1 KB) exceeds the 256 KB limit for this revision."]
    );

    let many = |count: usize| {
        (0..count)
            .map(|n| document(&format!("{n}.txt"), ""))
            .collect::<Vec<_>>()
    };
    saved(hub.create_skill(&with_documents("Ten", many(10))).unwrap());
    assert_eq!(
        invalid(
            hub.create_skill(&with_documents("Eleven", many(11)))
                .unwrap()
        )
        .documents
        .unwrap(),
        ["A revision can have 10 documents. Remove one to add another."]
    );
}

#[test]
fn a_loaded_skill_includes_the_documents_that_fit_and_lists_the_rest() {
    let hub = hub();
    let (member, key) = proposer(&hub);
    let long = "0123456789abcde\n".repeat(4096);
    let skill = create_on_with(
        &hub,
        vec![
            document("first.md", "First text"),
            document("long.csv", &long),
            document("last.json", "{\"last\":true}"),
        ],
    );
    let id = skill.summary.id;
    open_turn(&hub, member);
    let text = hub.load_skill(&key, id).unwrap();
    assert!(text.contains("\n\nFollow the files.\n\n## Reference documents\n"));
    assert!(text.contains("- first.md: included below\n"));
    assert!(text.contains(
        "- long.csv (64 KB, 3 page(s)): not included, read it with hub_skill_document\n"
    ));
    assert!(text.contains("\n--- Start of first.md ---\nFirst text\n--- End of first.md ---\n"));
    assert!(text.contains("{\"last\":true}"));
    assert!(!text.contains("0123456789"));
    assert_eq!(hub.load_skill(&key, id).unwrap(), text);

    // The pages put together are the document, whatever case the agent writes its name in.
    let mut joined = String::new();
    for page in 1..=3 {
        let text = hub
            .read_skill_document(&key, id, "LONG.csv", Some(page))
            .unwrap();
        assert!(crate::text::estimate_tokens(&text) <= 8_000);
        let (header, body) = text.split_once("\n\n").unwrap();
        let next = match page {
            3 => String::new(),
            _ => format!(" Continue with page {}.", page + 1),
        };
        assert_eq!(
            header,
            format!("long.csv from skill #{id}, page {page} of 3.{next}")
        );
        assert!(body.ends_with('\n'), "a page ends at a line break");
        joined.push_str(body);
    }
    assert_eq!(joined, long);

    for page in [0, 4] {
        let error = hub
            .read_skill_document(&key, id, "long.csv", Some(page))
            .unwrap_err();
        assert_eq!(error.to_string(), "Page must be between 1 and 3.");
    }
    let error = hub
        .read_skill_document(&key, id, "other.md", None)
        .unwrap_err();
    assert!(
        error
            .to_string()
            .contains("no document or script named other.md"),
        "{error}"
    );
}

#[test]
fn responses_stay_within_the_token_limit_and_never_cut_instructions() {
    let hub = hub();
    let (member, key) = proposer(&hub);
    open_turn(&hub, member);
    // Ten documents that each fit alone, with the longest names, in text that costs the most.
    let documents = (0..10)
        .map(|n| document(&format!("{n}{}.md", "名".repeat(116)), &"界".repeat(1_500)))
        .collect();
    let skill = create_on_with(&hub, documents);
    let text = hub.load_skill(&key, skill.summary.id).unwrap();
    assert!(crate::text::estimate_tokens(&text) <= 8_000);
    let included = text.matches(": included below\n").count();
    assert!((1..10).contains(&included), "{included}");
    assert_eq!(
        text.matches("read it with hub_skill_document").count(),
        10 - included
    );

    // One line without a break still pages, and the pages lose nothing.
    let name = format!("{}.md", "名".repeat(117));
    let wide = "界".repeat(DOCUMENT_MAX_BYTES / 3);
    let skill = create_on_with(&hub, vec![document(&name, &wide)]);
    hub.load_skill(&key, skill.summary.id).unwrap();
    let mut joined = String::new();
    for page in 1..=3 {
        let text = hub
            .read_skill_document(&key, skill.summary.id, &name, Some(page))
            .unwrap();
        assert!(crate::text::estimate_tokens(&text) <= 8_000);
        joined.push_str(text.split_once("\n\n").unwrap().1);
    }
    assert_eq!(joined, wide);

    // Instructions that use up the limit arrive whole, and the document is only listed.
    let instructions = "界".repeat(SKILL_INSTRUCTIONS_MAX_BYTES / 3);
    let skill = saved(
        hub.create_skill(&SkillDraft {
            documents: vec![document("a.md", "Short")],
            ..draft("Long", &instructions)
        })
        .unwrap(),
    );
    hub.set_skill_enabled(skill.summary.id, true).unwrap();
    let text = hub.load_skill(&key, skill.summary.id).unwrap();
    assert!(text.contains(&instructions));
    assert!(text.contains("- a.md (1 KB, 1 page(s)): not included"));
}

#[test]
fn documents_come_from_the_revision_loaded_in_the_turn() {
    let hub = hub();
    let (member, key) = proposer(&hub);
    let skill = create_on_with(&hub, vec![document("a.md", "Old text")]);
    let id = skill.summary.id;
    let read = || {
        hub.read_skill_document(&key, id, "a.md", None)
            .map_err(|e| e.to_string())
    };
    let refused =
        format!("Load skill #{id} with hub_skill in this turn before you read its documents.");
    assert_eq!(read().unwrap_err(), refused, "no active turn");
    open_turn(&hub, member);
    assert_eq!(read().unwrap_err(), refused, "not loaded in this turn");

    hub.load_skill(&key, id).unwrap();
    attach(&hub, &skill, vec![document("a.md", "New text")]);
    assert!(read().unwrap().ends_with("\n\nOld text"));
    // Loading again moves the turn to the new revision.
    hub.load_skill(&key, id).unwrap();
    assert!(read().unwrap().ends_with("\n\nNew text"));
    hub.set_skill_enabled(id, false).unwrap();
    hub.archive_skill(id).unwrap();
    assert!(read().unwrap().ends_with("\n\nNew text"));

    open_turn(&hub, member);
    assert_eq!(read().unwrap_err(), refused, "the next turn starts over");
}

// ---------------------------------------------------------------- scripts

fn script(name: &str, content: &str) -> SkillScriptInput {
    SkillScriptInput {
        name: name.into(),
        content: content.into(),
    }
}

fn with_scripts(name: &str, scripts: Vec<SkillScriptInput>) -> SkillDraft {
    SkillDraft {
        scripts,
        ..draft(name, "Run the scripts.")
    }
}

/// Save `scripts` as the whole script set of a skill. Its documents are dropped.
fn bundle(hub: &Hub, skill: &SkillDetail, scripts: Vec<SkillScriptInput>) -> SkillDetail {
    let edit = SkillEdit {
        draft: with_scripts(&skill.summary.name, scripts),
        base_revision_id: skill.summary.revision_id,
    };
    saved(hub.edit_skill(skill.summary.id, &edit).unwrap())
}

fn script_names(skill: &SkillDetail) -> Vec<&str> {
    skill.scripts.iter().map(|s| s.name.as_str()).collect()
}

fn script_problems(hub: &Hub, draft: SkillDraft) -> Vec<String> {
    invalid(hub.create_skill(&draft).unwrap()).scripts.unwrap()
}

#[test]
fn each_script_extension_picks_an_interpreter_and_a_media_type() {
    let hub = hub();
    let skill = saved(
        hub.create_skill(&SkillDraft {
            documents: vec![document("guide.md", "Guide")],
            scripts: vec![
                script("  build.SH ", "echo hi"),
                script("check.ps1", "Write-Host hi"),
                script("tool.py", "print('hi')"),
                script("run.js", "console.log('hi')"),
                script("run.mjs", "console.log('hi')"),
            ],
            ..draft("Release", "Run the scripts.")
        })
        .unwrap(),
    );
    assert_eq!(
        script_names(&skill),
        ["build.SH", "check.ps1", "tool.py", "run.js", "run.mjs"]
    );
    let interpreters: Vec<_> = skill.scripts.iter().map(|s| s.interpreter).collect();
    assert_eq!(
        interpreters,
        [
            Interpreter::Sh,
            Interpreter::Pwsh,
            Interpreter::Python,
            Interpreter::Node,
            Interpreter::Node
        ]
    );
    let stored: Vec<(String, String, String)> = hub
        .conn()
        .prepare(
            "SELECT name, media_type, interpreter FROM skill_revision_files
             WHERE kind = 'script' ORDER BY id",
        )
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    let media: Vec<_> = stored
        .iter()
        .map(|(_, m, i)| (m.as_str(), i.as_str()))
        .collect();
    assert_eq!(
        media,
        [
            ("text/x-shellscript", "sh"),
            ("text/x-powershell", "pwsh"),
            ("text/x-python", "python"),
            ("text/javascript", "node"),
            ("text/javascript", "node"),
        ]
    );
    assert_eq!(
        serde_json::to_value(&skill.scripts[1]).unwrap()["interpreter"],
        "pwsh"
    );

    // Documents and scripts are counted and listed apart.
    assert_eq!(document_names(&skill), ["guide.md"]);
    assert_eq!(
        (skill.summary.document_count, skill.summary.script_count),
        (1, 5)
    );
    let listed = hub.list_skills(false).unwrap().remove(0);
    assert_eq!((listed.document_count, listed.script_count), (1, 5));
    assert_eq!(hub.skill(skill.summary.id).unwrap(), skill);

    let cjs = saved(
        hub.create_skill(&with_scripts("Node", vec![script("x.cjs", "")]))
            .unwrap(),
    );
    assert_eq!(cjs.scripts[0].interpreter, Interpreter::Node);
}

#[test]
fn a_stored_interpreter_this_build_does_not_know_is_an_error() {
    let hub = hub();
    let skill = saved(
        hub.create_skill(&with_scripts("Release", vec![script("a.sh", "echo")]))
            .unwrap(),
    );
    {
        let conn = hub.conn();
        conn.pragma_update(None, "ignore_check_constraints", true)
            .unwrap();
        conn.execute(
            "UPDATE skill_revision_files SET interpreter = 'ruby' WHERE kind = 'script'",
            [],
        )
        .unwrap();
    }
    let error = hub.skill(skill.summary.id).unwrap_err();
    assert!(error.to_string().contains("interpreter"), "{error:#}");
}

#[test]
fn script_problems_are_reported_together_and_write_nothing() {
    let hub = hub();
    let big = "a".repeat(SCRIPT_MAX_BYTES + 1);
    let fields = invalid(
        hub.create_skill(&SkillDraft {
            documents: vec![document("Notes.md", "Notes")],
            scripts: vec![
                script("ok.sh", "echo"),
                script("OK.SH", "echo"),
                script("big.py", &big),
                script("tool.rb", "puts"),
                script("zero.sh", "a\0b"),
                script("notes.MD", "echo"),
                script("bin/run.sh", "echo"),
                script("  ", "echo"),
                script("sh", "echo"),
                script(".sh", "echo"),
            ],
            ..draft("Release", "Text")
        })
        .unwrap(),
    );
    assert_eq!(fields.documents, None);
    assert_eq!(
        fields.scripts.unwrap(),
        [
            "A revision can have 5 scripts. Remove one to add another.",
            "OK.SH is already attached. Rename or replace the existing script.",
            "big.py is 17 KB. Each script must be 16 KB or smaller.",
            "tool.rb is not supported. Add .sh, .ps1, .py, .js, .mjs, or .cjs files.",
            "zero.sh is not a text file.",
            "notes.MD is not supported. Add .sh, .ps1, .py, .js, .mjs, or .cjs files.",
            "bin/run.sh is not a valid file name. Rename it and try again.",
            "Script names must be 1 to 120 characters.",
            "sh is not supported. Add .sh, .ps1, .py, .js, .mjs, or .cjs files.",
            ".sh is not supported. Add .sh, .ps1, .py, .js, .mjs, or .cjs files.",
        ]
    );
    assert_eq!(
        (revision_rows(&hub), skill_count(&hub), blob_rows(&hub)),
        (0, 0, 0)
    );

    // A script cannot take the name of a document, whatever the case. Today no extension is both,
    // so this is checked on the inputs directly.
    let inputs = [script("build.sh", "echo")];
    let documents = [document("Build.SH", "x")];
    assert_eq!(
        scripts::check(&inputs, &documents).unwrap_err(),
        ["build.sh is already attached as a document. Rename the script."]
    );
    assert!(scripts::check(&inputs, &[document("build.md", "x")]).is_ok());
}

#[test]
fn hidden_and_bidirectional_characters_are_refused_in_scripts() {
    let hub = hub();
    for (content, code) in [
        ("echo hi # \u{202E}fdp.exe", "U+202E"),
        ("echo \u{2066}hi", "U+2066"),
        ("echo hi\u{200B}", "U+200B"),
        ("\u{FEFF}echo hi", "U+FEFF"),
        ("echo \u{1b}[2Jhi", "U+001B"),
    ] {
        assert_eq!(
            script_problems(
                &hub,
                with_scripts("Release", vec![script("run.sh", content)])
            ),
            [format!(
                "run.sh contains a hidden character ({code}). Remove it so the approval card shows exactly what runs."
            )]
        );
    }
    // NUL keeps its own message, and tabs and Windows line endings stay allowed.
    assert_eq!(
        script_problems(
            &hub,
            with_scripts("Release", vec![script("run.sh", "a\0b")])
        ),
        ["run.sh is not a text file."]
    );
    let skill = saved(
        hub.create_skill(&with_scripts(
            "Release",
            vec![script("run.sh", "if true; then\r\n\techo hi\r\nfi\r\n")],
        ))
        .unwrap(),
    );
    assert_eq!(script_names(&skill), ["run.sh"]);
}

#[test]
fn script_limits_accept_the_boundary() {
    let hub = hub();
    let full = "a".repeat(SCRIPT_MAX_BYTES);
    assert_eq!(SCRIPT_MAX_BYTES, 16 * 1024);
    let five = |content: &str| {
        (0..5)
            .map(|n| script(&format!("{n}.sh"), content))
            .collect::<Vec<_>>()
    };
    let skill = saved(
        hub.create_skill(&with_scripts("Full", five(&full)))
            .unwrap(),
    );
    assert_eq!(skill.summary.script_count, 5);
    assert_eq!(skill.scripts[0].size_bytes, 16 * 1024);
    // Five copies of one text are stored once.
    assert_eq!(blob_rows(&hub), 1);

    let mut six = five("echo");
    six.push(script("5.sh", "echo"));
    assert_eq!(
        script_problems(&hub, with_scripts("Six", six)),
        ["A revision can have 5 scripts. Remove one to add another."]
    );
    // The size limit counts bytes, not characters.
    let wide = "界".repeat(SCRIPT_MAX_BYTES / 3 + 1);
    assert_eq!(
        script_problems(&hub, with_scripts("Wide", vec![script("w.py", &wide)])),
        ["w.py is 17 KB. Each script must be 16 KB or smaller."]
    );
}

#[test]
fn each_revision_keeps_its_own_scripts() {
    let hub = hub();
    let documented = saved(
        hub.create_skill(&SkillDraft {
            documents: vec![document("guide.md", "Guide")],
            scripts: vec![script("a.sh", "echo a"), script("b.py", "print('b')")],
            ..draft("Release", "Run the scripts.")
        })
        .unwrap(),
    );
    let id = documented.summary.id;
    assert_eq!(documented.summary.revision, 1);
    let keep_guide = |scripts: Vec<SkillScriptInput>| SkillEdit {
        draft: SkillDraft {
            documents: vec![document("guide.md", "Guide")],
            scripts,
            ..draft("Release", "Run the scripts.")
        },
        base_revision_id: hub.skill(id).unwrap().summary.revision_id,
    };

    // The same scripts in another order write no revision.
    let same = saved(
        hub.edit_skill(
            id,
            &keep_guide(vec![script("b.py", "print('b')"), script("a.sh", "echo a")]),
        )
        .unwrap(),
    );
    assert_eq!(same, documented);

    // A script that changes writes the next revision, and the other scripts and documents stay.
    let second = saved(
        hub.edit_skill(
            id,
            &keep_guide(vec![
                script("a.sh", "echo a2"),
                script("b.py", "print('b')"),
            ]),
        )
        .unwrap(),
    );
    assert_eq!(second.summary.revision, 2);
    assert_eq!(document_names(&second), ["guide.md"]);
    let sha = |skill: &SkillDetail| -> Vec<String> {
        skill.documents.iter().map(|d| d.sha256.clone()).collect()
    };
    assert_eq!(sha(&second), sha(&documented));
    assert_eq!(second.scripts[1].sha256, documented.scripts[1].sha256);
    assert_eq!(blob_rows(&hub), 4);

    // So does a change of scripts alone, and removing every script.
    let third = saved(
        hub.edit_skill(id, &keep_guide(vec![script("a.sh", "echo a2")]))
            .unwrap(),
    );
    assert_eq!(third.summary.revision, 3);
    let fourth = saved(hub.edit_skill(id, &keep_guide(Vec::new())).unwrap());
    assert_eq!(
        (fourth.summary.revision, fourth.summary.script_count),
        (4, 0)
    );
    assert_eq!(fourth.summary.document_count, 1);

    // An old revision still has its scripts and their text.
    let old = hub.skill_revision(id, 1).unwrap();
    assert_eq!(old.scripts, documented.scripts);
    let text = hub.skill_script(id, 1, documented.scripts[0].id).unwrap();
    assert_eq!(text.content, "echo a");
    assert_eq!(text.meta, documented.scripts[0]);
    assert_eq!(
        hub.skill_script(id, 2, second.scripts[0].id)
            .unwrap()
            .content,
        "echo a2"
    );
}

#[test]
fn documents_never_list_scripts_and_scripts_never_list_documents() {
    let hub = hub();
    let skill = saved(
        hub.create_skill(&SkillDraft {
            documents: vec![document("a.md", "A"), document("b.txt", "B")],
            scripts: vec![script("c.sh", "echo c")],
            ..draft("Release", "Both.")
        })
        .unwrap(),
    );
    let revision_id = skill.summary.revision_id;
    let conn = hub.conn();
    assert_eq!(
        documents::list_with_content(&conn, revision_id)
            .unwrap()
            .len(),
        2
    );
    assert!(
        documents::find_by_name(&conn, revision_id, "c.sh")
            .unwrap()
            .is_none()
    );
    assert!(
        documents::find(&conn, revision_id, skill.scripts[0].id)
            .unwrap()
            .is_none()
    );
    assert!(
        scripts::find_by_name(&conn, revision_id, "A.md")
            .unwrap()
            .is_none()
    );
    assert!(
        scripts::find(&conn, revision_id, skill.documents[0].id)
            .unwrap()
            .is_none()
    );
    assert_eq!(
        scripts::find_by_name(&conn, revision_id, "C.SH")
            .unwrap()
            .unwrap()
            .content,
        "echo c"
    );
}

#[test]
fn scripts_must_belong_to_the_skill_revision() {
    let hub = hub();
    let skill = saved(
        hub.create_skill(&SkillDraft {
            documents: vec![document("a.md", "A")],
            scripts: vec![script("a.sh", "echo")],
            ..draft("Release", "Both.")
        })
        .unwrap(),
    );
    let other = create(&hub, "Other");
    let id = skill.summary.id;
    let script_id = skill.scripts[0].id;
    let missing = |error: anyhow::Error| error.is::<SkillNotFound>();

    assert!(hub.skill_script(id, 1, script_id).is_ok());
    // A document id is not a script.
    assert!(missing(
        hub.skill_script(id, 1, skill.documents[0].id).unwrap_err()
    ));
    assert!(missing(
        hub.skill_script(id, 1, script_id + 100).unwrap_err()
    ));
    assert!(missing(hub.skill_script(id, 2, script_id).unwrap_err()));
    assert!(missing(hub.skill_script(999, 1, script_id).unwrap_err()));
    assert!(missing(
        hub.skill_script(other.summary.id, 1, script_id)
            .unwrap_err()
    ));
    // A script id is not a document.
    assert!(missing(hub.skill_document(id, 1, script_id).unwrap_err()));
}

#[test]
fn a_loaded_skill_lists_its_scripts_last() {
    let hub = hub();
    let (member, key) = proposer(&hub);
    let skill = saved(
        hub.create_skill(&SkillDraft {
            documents: vec![document("guide.md", "Guide text")],
            scripts: vec![
                script("build.sh", "echo build\n"),
                script("Check.PS1", &"x".repeat(2048)),
            ],
            ..draft("Release", "Run the scripts.")
        })
        .unwrap(),
    );
    let id = skill.summary.id;
    hub.set_skill_enabled(id, true).unwrap();
    open_turn(&hub, member);
    let text = hub.load_skill(&key, id).unwrap();

    let hash = |n: usize| skill.scripts[n].sha256[..12].to_string();
    let section = format!(
        "\n\n## Scripts\nThese scripts belong to this skill revision. Read one with hub_skill_document before you run it. Run one only with hub_skill_run(member_key, skill_id, script): Strix asks the user before a run unless the user always allows that script in this project, then runs the stored script in the project directory. Do not ask the user to always allow a script. Never copy a script into a shell command.\n- build.sh (sh, 1 KB, SHA-256 {}): run with hub_skill_run\n- Check.PS1 (pwsh, 2 KB, SHA-256 {}): run with hub_skill_run\n",
        hash(0),
        hash(1)
    );
    assert!(text.ends_with(&section), "{text}");
    assert!(text.find("## Reference documents").unwrap() < text.find("## Scripts").unwrap());
    assert!(!text.contains("echo build"), "script text is not included");

    // A skill without scripts has no such section.
    let plain = create_on_with(&hub, vec![document("a.md", "A")]);
    assert!(
        !hub.load_skill(&key, plain.summary.id)
            .unwrap()
            .contains("## Scripts")
    );
    // Neither has one without documents.
    let only = bundle(&hub, &create(&hub, "Only"), vec![script("a.sh", "echo")]);
    hub.set_skill_enabled(only.summary.id, true).unwrap();
    let text = hub.load_skill(&key, only.summary.id).unwrap();
    assert!(text.contains("\n\n## Scripts\n") && !text.contains("## Reference documents"));
}

#[test]
fn scripts_leave_room_for_documents_within_the_response_limit() {
    let hub = hub();
    let (member, key) = proposer(&hub);
    open_turn(&hub, member);
    let mut included = 0;
    let mut listed = 0;
    // The size of the document sweeps across the point where it stops fitting.
    for chars in (30_000..=32_000).step_by(25) {
        let skill = saved(
            hub.create_skill(&SkillDraft {
                documents: vec![document("big.txt", &"a".repeat(chars))],
                scripts: (0..5)
                    .map(|n| script(&format!("a-long-script-name-{n}.sh"), &format!("echo {n}")))
                    .collect(),
                ..draft(&format!("Release {chars}"), "Run the scripts.")
            })
            .unwrap(),
        );
        hub.set_skill_enabled(skill.summary.id, true).unwrap();
        let text = hub.load_skill(&key, skill.summary.id).unwrap();
        assert!(
            crate::text::estimate_tokens(&text) <= 8_000,
            "{chars} characters"
        );
        assert!(text.contains("hub_skill_run"));
        if text.contains("- big.txt: included below") {
            included += 1;
        } else {
            listed += 1;
        }
    }
    assert!(
        included > 0 && listed > 0,
        "{included} included, {listed} listed"
    );
}

#[test]
fn an_agent_reads_a_script_like_a_document_without_recording_it() {
    let hub = hub();
    let (member, key) = proposer(&hub);
    let body = "echo line\n".repeat(100);
    let skill = saved(
        hub.create_skill(&SkillDraft {
            documents: vec![document("guide.md", "Guide")],
            scripts: vec![script("Deploy.sh", &body)],
            ..draft("Release", "Run the scripts.")
        })
        .unwrap(),
    );
    let id = skill.summary.id;
    hub.set_skill_enabled(id, true).unwrap();
    open_turn(&hub, member);
    assert!(
        hub.read_skill_document(&key, id, "deploy.sh", None)
            .is_err()
    );
    hub.load_skill(&key, id).unwrap();

    let text = hub
        .read_skill_document(&key, id, "deploy.SH", None)
        .unwrap();
    assert_eq!(
        text,
        format!("Deploy.sh from skill #{id}, page 1 of 1.\n\n{body}")
    );
    // A document and a script share one namespace, and the document still reads.
    assert!(
        hub.read_skill_document(&key, id, "guide.md", None)
            .unwrap()
            .ends_with("\n\nGuide")
    );
    let error = hub
        .read_skill_document(&key, id, "nope.sh", None)
        .unwrap_err();
    assert!(
        error
            .to_string()
            .contains("has no document or script named nope.sh"),
        "{error}"
    );
    let error = hub
        .read_skill_document(&key, id, "deploy.sh", Some(2))
        .unwrap_err();
    assert_eq!(error.to_string(), "Page must be between 1 and 1.");
}

/// Always allow the script `name` of the skill's current revision in a project.
fn trust(hub: &Hub, project: &str, skill: i64, name: &str) {
    let conn = hub.conn();
    conn.execute(
        "INSERT OR IGNORE INTO projects(name, folder) VALUES (?1, '/work/' || ?1)",
        [project],
    )
    .unwrap();
    let added = conn
        .execute(
            "INSERT INTO skill_script_trusts(project_id, skill_id, script_name, sha256)
             SELECT p.id, s.id, f.name, f.sha256 FROM projects p, skills s
             JOIN skill_revision_files f ON f.revision_id = s.current_revision_id
             WHERE p.name = ?1 AND s.id = ?2 AND f.name = ?3",
            rusqlite::params![project, skill, name],
        )
        .unwrap();
    assert_eq!(added, 1);
}

fn trusted(hub: &Hub, skill: i64) -> Vec<(String, String)> {
    hub.skill_script_trusts(skill)
        .unwrap()
        .into_iter()
        .map(|t| (t.script_name, t.project_name))
        .collect()
}

#[test]
fn script_trusts_are_listed_by_script_then_project_and_pruned_by_edits() {
    let hub = hub();
    let skill = saved(
        hub.create_skill(&with_scripts(
            "Release",
            vec![
                script("b.sh", "echo b"),
                script("a.sh", "echo a"),
                script("c.sh", "echo c"),
            ],
        ))
        .unwrap(),
    );
    let other = saved(
        hub.create_skill(&with_scripts("Other", vec![script("a.sh", "echo a")]))
            .unwrap(),
    );
    let id = skill.summary.id;
    for (project, name) in [
        ("web", "b.sh"),
        ("web", "a.sh"),
        ("api", "b.sh"),
        ("api", "c.sh"),
    ] {
        trust(&hub, project, id, name);
    }
    trust(&hub, "web", other.summary.id, "a.sh");
    let pair = |script: &str, project: &str| (script.to_string(), project.to_string());
    assert_eq!(
        trusted(&hub, id),
        [
            pair("a.sh", "web"),
            pair("b.sh", "api"),
            pair("b.sh", "web"),
            pair("c.sh", "api"),
        ]
    );

    // `a.sh` changes, `b.sh` stays and `c.sh` is removed.
    bundle(
        &hub,
        &skill,
        vec![script("a.sh", "echo changed"), script("b.sh", "echo b")],
    );
    assert_eq!(
        trusted(&hub, id),
        [pair("b.sh", "api"), pair("b.sh", "web")]
    );
    assert_eq!(trusted(&hub, other.summary.id), [pair("a.sh", "web")]);

    let missing = hub.skill_script_trusts(999).unwrap_err();
    assert!(missing.is::<SkillNotFound>(), "{missing}");
    let missing = hub.revoke_skill_script_trust(999).unwrap_err();
    assert_eq!(
        missing.to_string(),
        "Skill script trust #999 does not exist"
    );
}
