use super::*;
use crate::db;

fn hub() -> Hub {
    Hub::new(db::open_in_memory().unwrap(), "http://127.0.0.1:7777")
}

fn draft(name: &str, instructions: &str) -> SkillDraft {
    described(name, "When reviewing code.", instructions)
}

fn described(name: &str, description: &str, instructions: &str) -> SkillDraft {
    SkillDraft {
        name: name.into(),
        description: description.into(),
        instructions: instructions.into(),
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
    hub.add_test_member(&room.code, "claude_code", None)
        .unwrap()
        .1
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
    let (skill, proposed_id) = tracing::subscriber::with_default(subscriber, || {
        let skill = saved(
            h.create_skill(&described(name, "Private description 界", text))
                .unwrap(),
        );
        let skill = saved(
            h.edit_skill(skill.summary.id, &edit(&skill, name, "Changed 界"))
                .unwrap(),
        );
        // Switching, loading, and proposing log ids and state, never the text. Repeating a
        // switch changes nothing and logs nothing.
        h.set_skill_enabled(skill.summary.id, true).unwrap();
        h.set_skill_enabled(skill.summary.id, true).unwrap();
        h.load_skill(&key, skill.summary.id).unwrap();
        h.propose_skill(&key, &described(name, "Private description 界", text))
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
        saved(
            h.edit_skill(skill.summary.id, &edit(&skill, name, "Changed 界"))
                .unwrap(),
        );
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
    assert!(edited[0].contains("revision=2"));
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

/// A member that holds a role in a new room: the member id and key.
fn proposer(hub: &Hub) -> (i64, String) {
    let code = hub.create_room("", "Work", None, "review").unwrap().code;
    let (id, key) = hub.add_test_member(&code, "claude_code", None).unwrap();
    hub.assign_role(id, Some("Coder")).unwrap();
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
            &described("Triage", "When triaging bugs.", "Ask first."),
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
        .propose_skill(&key, &described("Triage", "  ", "Ask first."))
        .unwrap_err()
        .to_string();
    assert_eq!(error, DESCRIPTION_REQUIRED_WHILE_ON);
    let error = hub
        .propose_skill(&key, &described("", "", ""))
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
    hub.assign_role(id, None).unwrap();
    let before = skill_count(&hub);
    let error = hub
        .propose_skill(&key, &described("Triage", "When triaging.", "Ask first."))
        .unwrap_err();
    assert_eq!(error.to_string(), "Observers cannot propose skills");
    assert_eq!(skill_count(&hub), before);
}
