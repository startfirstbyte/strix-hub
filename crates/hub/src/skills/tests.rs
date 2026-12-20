use super::*;
use crate::db;

fn hub() -> Hub {
    Hub::new(db::open_in_memory().unwrap(), "http://127.0.0.1:7777")
}

fn draft(name: &str, instructions: &str) -> SkillDraft {
    SkillDraft {
        name: name.into(),
        instructions: instructions.into(),
    }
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
        hub.create_skill(&draft("  Review PRs  ", "  Check the diff.\n"))
            .unwrap(),
    );
    assert_eq!(skill.summary.name, "Review PRs");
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
    let old = hub.skill_revision(first.summary.revision_id).unwrap();
    assert_eq!(
        (old.name.as_str(), old.instructions.as_str()),
        ("Review", "Do the thing.")
    );
    assert_eq!((old.skill_id, old.revision), (first.summary.id, 1));
    let new = hub.skill_revision(second.summary.revision_id).unwrap();
    assert_eq!(
        (new.name.as_str(), new.instructions.as_str()),
        ("Review PRs", "Be strict.")
    );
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
    assert_eq!(revision_rows(&hub), 1);
    assert_eq!(hub.skill(first.summary.id).unwrap(), first);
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
        hub.skill_revision(first.summary.revision_id)
            .unwrap()
            .instructions,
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
        hub.skill_revision(999).unwrap_err(),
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
    let skill = tracing::subscriber::with_default(subscriber, || {
        let skill = saved(h.create_skill(&draft(name, text)).unwrap());
        let skill = saved(
            h.edit_skill(skill.summary.id, &edit(&skill, name, "Changed 界"))
                .unwrap(),
        );
        // A no-op edit and a repeated archive or restore change nothing and log nothing.
        saved(
            h.edit_skill(skill.summary.id, &edit(&skill, name, "Changed 界"))
                .unwrap(),
        );
        h.archive_skill(skill.summary.id).unwrap();
        h.archive_skill(skill.summary.id).unwrap();
        h.restore_skill(skill.summary.id).unwrap();
        h.restore_skill(skill.summary.id).unwrap();
        skill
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
    assert!(
        !log.contains('界'),
        "skill names and instructions stay out of the log"
    );
}
