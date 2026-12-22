//! Skills in briefings and on replies: the list an agent chooses from, and the tag a reply gets.

use super::skill_list::skill_list_section;
use super::*;
use crate::db;
use crate::skills::{AgentSkill, SkillDocumentInput, SkillDraft, SkillEdit};

fn hub() -> Hub {
    Hub::new(db::open_in_memory().unwrap(), "http://127.0.0.1:7777")
}

/// A member holding the Code label in a new room: the code, the member key and the member id.
fn coder(h: &Hub) -> (String, String, i64) {
    let code = h.create_room("", "Work", None, "review").unwrap().code;
    let (id, key) = h.add_test_member(&code, "claude_code").unwrap();
    h.set_test_labels(id, &["Code"]).unwrap();
    (code, key, id)
}

fn add_skill(h: &Hub, name: &str, description: &str, instructions: &str, on: bool) -> i64 {
    let outcome = h
        .create_skill(&SkillDraft {
            name: name.into(),
            description: description.into(),
            instructions: instructions.into(),
            documents: Vec::new(),
            scripts: Vec::new(),
        })
        .unwrap();
    let crate::skills::SaveOutcome::Saved { skill } = outcome else {
        panic!("expected Saved, got {outcome:?}");
    };
    let id = skill.summary.id;
    if on {
        h.set_skill_enabled(id, true).unwrap();
    }
    id
}

fn rename(h: &Hub, id: i64, name: &str, instructions: &str) {
    let skill = h.skill(id).unwrap();
    h.edit_skill(
        id,
        &SkillEdit {
            draft: SkillDraft {
                name: name.into(),
                description: skill.summary.description,
                instructions: instructions.into(),
                documents: Vec::new(),
                scripts: Vec::new(),
            },
            base_revision_id: skill.summary.revision_id,
        },
    )
    .unwrap();
}

/// Open a turn for `member`, the way the runner does before the agent starts.
fn open_turn(h: &Hub, member: i64) -> TurnStart {
    let turn = h.turn_start(member).unwrap();
    h.register_turn(&h.conn(), member, &turn).unwrap();
    turn
}

fn tags(h: &Hub, code: &str, message: i64) -> Vec<(i64, i64, String)> {
    h.messages(code, message - 1)
        .unwrap()
        .remove(0)
        .skills
        .into_iter()
        .map(|s| (s.skill_id, s.revision, s.name))
        .collect()
}

fn last_id(h: &Hub, code: &str) -> i64 {
    h.messages(code, 0).unwrap().last().unwrap().id
}

fn tag_rows(h: &Hub) -> i64 {
    h.conn()
        .query_row("SELECT count(*) FROM message_skills", [], |r| r.get(0))
        .unwrap()
}

// ---------------------------------------------------------------- the briefing

#[test]
fn every_read_lists_the_skills_that_are_on_and_follows_changes() {
    let h = hub();
    let (code, key, _) = coder(&h);
    h.post_user(&code, "Start").unwrap();
    let brief = h.read(&key).unwrap();
    assert!(
        !brief.contains("## Skills"),
        "an empty library adds nothing: {brief}"
    );

    let review = add_skill(
        &h,
        "Review PRs",
        "When a pull request needs a review.\nBe quick.",
        "Be strict.",
        true,
    );
    let off = add_skill(&h, "Release", "When shipping.", "Tag it.", false);
    h.post_user(&code, "Next").unwrap();
    // This read is a resumed one: the member already read up to the first message.
    let brief = h.read(&key).unwrap();
    let intro = "\n## Skills\nThe user turned on these skills. This list replaces earlier ones. When one fits the current request, or the user names it, load it with hub_skill before you start and follow it for this turn only. If none fits, continue without one.\n";
    assert!(brief.contains(intro), "{brief}");
    assert!(
        brief.contains(&format!(
            "- #{review} Review PRs: When a pull request needs a review. Be quick.\n"
        )),
        "{brief}"
    );
    assert!(!brief.contains(&format!("#{off}")), "{brief}");
    assert!(
        !brief.contains("Be strict."),
        "instructions stay out of the list"
    );

    // The list comes before the messages and appears again on a read with no news.
    assert!(brief.find("## Skills").unwrap() < brief.find("## New messages").unwrap());
    let again = h.read(&key).unwrap();
    assert!(again.contains(intro) && again.contains(&format!("- #{review} Review PRs:")));

    // Changes between two reads show in the next one.
    h.set_skill_enabled(off, true).unwrap();
    let both = h.read(&key).unwrap();
    assert!(
        both.contains(&format!("- #{off} Release: When shipping.")),
        "{both}"
    );
    h.set_skill_enabled(review, false).unwrap();
    h.archive_skill(off).unwrap();
    let none = h.read(&key).unwrap();
    assert!(
        none.contains(
            "\n## Skills\nNo skills are on. Do not follow a skill you loaded in an earlier turn.\n"
        ),
        "{none}"
    );
    assert!(!none.contains("- #"), "{none}");
}

#[test]
fn a_fresh_read_and_the_isolated_preview_list_the_skills() {
    let h = hub();
    let (code, key, _) = coder(&h);
    let id = add_skill(&h, "Review", "When reviewing.", "Be strict.", true);
    h.post_user(&code, "Start").unwrap();
    let preview = h.preview_isolated_briefing(&key).unwrap().text;
    assert!(
        preview.contains(&format!("- #{id} Review: When reviewing.")),
        "{preview}"
    );
    let fresh = h.read(&key).unwrap();
    assert!(
        fresh.contains(&format!("- #{id} Review: When reviewing.")),
        "{fresh}"
    );
}

#[test]
fn observers_get_no_skill_list() {
    let h = hub();
    let (code, key, id) = coder(&h);
    add_skill(&h, "Review", "When reviewing.", "Be strict.", true);
    h.post_user(&code, "Start").unwrap();
    h.conn()
        .execute("UPDATE members SET observer = 1 WHERE id = ?1", [id])
        .unwrap();
    assert!(!h.read(&key).unwrap().contains("## Skills"));
}

#[test]
fn skill_list_is_flattened_and_capped() {
    let skill = |id, name: &str, description: &str| AgentSkill {
        id,
        name: name.into(),
        description: description.into(),
    };
    let section = skill_list_section(&[skill(4, "Two\nlines", " a\n\n b\t c ")]);
    assert!(section.ends_with("- #4 Two lines: a b c\n"), "{section:?}");

    let skills: Vec<AgentSkill> = (1..=12)
        .map(|id| skill(id, "Name", &"日".repeat(300)))
        .collect();
    let section = skill_list_section(&skills);
    let shown = section.lines().filter(|l| l.starts_with("- #")).count();
    assert!((1..12).contains(&shown), "{section}");
    let list_tokens: usize = section
        .lines()
        .filter(|l| l.starts_with("- #"))
        .map(|l| text::estimate_tokens(&format!("{l}\n")))
        .sum();
    assert!(list_tokens <= 3_000, "{list_tokens}");
    assert!(
        section.ends_with(&format!(
            "({} more skills are on but do not fit in this list.)\n",
            12 - shown
        )),
        "{section}"
    );
    // The skills that fit are the first ones, in order.
    assert!(
        section.contains("- #1 Name:") && !section.contains(&format!("- #{} Name:", shown + 1))
    );

    let one_left = skill_list_section(&skills[..=shown]);
    assert!(
        one_left.ends_with("(1 more skill is on but does not fit in this list.)\n"),
        "{one_left}"
    );
    assert!(!skill_list_section(&skills[..shown]).contains("more skill"));
}

#[test]
fn the_skill_list_does_not_squeeze_the_messages_below_their_floor() {
    let h = hub();
    let (code, key, _) = coder(&h);
    for n in 0..12 {
        add_skill(&h, &format!("Skill {n}"), &"日".repeat(300), "Text.", true);
    }
    h.post_user(&code, "Start").unwrap();
    h.read(&key).unwrap();
    // About 6,300 tokens: more than 8,000 minus the list, less than the 8,000 floor.
    for _ in 0..5 {
        h.post_user(&code, &"x".repeat(5_000)).unwrap();
    }
    let brief = h.read(&key).unwrap();
    assert!(brief.contains("## New messages (5)"), "{brief}");
    assert!(!brief.contains("omitted"), "the floor keeps every message");
}

// ---------------------------------------------------------------- the reply tag

#[test]
fn the_final_reply_carries_the_revision_that_was_loaded() {
    let h = hub();
    let (code, key, member) = coder(&h);
    let id = add_skill(&h, "Review", "When reviewing.", "Be strict.", true);
    let turn = open_turn(&h, member);
    h.load_skill(&key, id).unwrap();
    // The user edits, turns off and archives the skill while the agent works.
    rename(&h, id, "Review PRs", "Be kind.");
    h.set_skill_enabled(id, false).unwrap();
    h.archive_skill(id).unwrap();

    let reply = h
        .post_turn_reply(member, &turn, "Reviewed.")
        .unwrap()
        .unwrap();
    assert_eq!(tags(&h, &code, reply), [(id, 1, "Review".to_string())]);
    let json = serde_json::to_value(h.messages(&code, reply - 1).unwrap().remove(0)).unwrap();
    assert_eq!(
        json["skills"],
        serde_json::json!([{"skill_id": id, "revision": 1, "name": "Review"}])
    );
}

#[test]
fn a_reply_without_a_skill_has_no_skills_field() {
    let h = hub();
    let (code, _, member) = coder(&h);
    add_skill(&h, "Review", "When reviewing.", "Be strict.", true);
    let turn = open_turn(&h, member);
    let reply = h.post_turn_reply(member, &turn, "Done.").unwrap().unwrap();
    let json = serde_json::to_value(h.messages(&code, reply - 1).unwrap().remove(0)).unwrap();
    assert!(json.get("skills").is_none(), "{json}");
    assert_eq!(tag_rows(&h), 0);
}

#[test]
fn loading_a_skill_twice_in_a_turn_records_it_once_with_the_latest_revision() {
    let h = hub();
    let (code, key, member) = coder(&h);
    let first = add_skill(&h, "Review", "When reviewing.", "v1", true);
    let second = add_skill(&h, "Release", "When shipping.", "v1", true);
    let turn = open_turn(&h, member);
    h.load_skill(&key, first).unwrap();
    h.load_skill(&key, second).unwrap();
    rename(&h, first, "Review", "v2");
    h.load_skill(&key, first).unwrap();

    let reply = h.post_turn_reply(member, &turn, "Done.").unwrap().unwrap();
    assert_eq!(
        tags(&h, &code, reply),
        [
            (first, 2, "Review".to_string()),
            (second, 1, "Release".to_string())
        ]
    );
    assert_eq!(tag_rows(&h), 2);
}

#[test]
fn the_next_turn_starts_without_skills() {
    let h = hub();
    let (code, key, member) = coder(&h);
    let id = add_skill(&h, "Review", "When reviewing.", "Be strict.", true);
    let turn = open_turn(&h, member);
    h.load_skill(&key, id).unwrap();
    h.post_turn_reply(member, &turn, "First.").unwrap().unwrap();

    assert!(h.turn_start(member).unwrap().skill_revisions.is_empty());
    let next = open_turn(&h, member);
    let reply = h
        .post_turn_reply(member, &next, "Second.")
        .unwrap()
        .unwrap();
    assert!(tags(&h, &code, reply).is_empty());
    assert_eq!(tag_rows(&h), 1);
}

#[test]
fn only_the_final_reply_is_tagged_not_interim_posts() {
    let h = hub();
    let (code, key, member) = coder(&h);
    let id = add_skill(&h, "Review", "When reviewing.", "Be strict.", true);
    let turn = open_turn(&h, member);
    h.post_agent(&key, "WIP: reading the diff", None).unwrap();
    let interim = last_id(&h, &code);
    h.load_skill(&key, id).unwrap();
    h.post_agent(&key, "DONE reviewed", None).unwrap();
    let repeated = last_id(&h, &code);
    let before = h.messages(&code, 0).unwrap().len();

    // The final reply repeats a message the agent already posted, so that message gets the tag.
    let reply = h
        .post_turn_reply(member, &turn, "DONE reviewed\n")
        .unwrap()
        .unwrap();
    assert_eq!(reply, repeated);
    assert_eq!(h.messages(&code, 0).unwrap().len(), before);
    assert_eq!(tags(&h, &code, repeated), [(id, 1, "Review".to_string())]);
    assert!(tags(&h, &code, interim).is_empty());
    // A second call changes nothing.
    h.post_turn_reply(member, &turn, "DONE reviewed").unwrap();
    assert_eq!(tag_rows(&h), 1);
}

#[test]
fn a_turn_that_posts_nothing_records_nothing() {
    let h = hub();
    let (_, key, member) = coder(&h);
    let id = add_skill(&h, "Review", "When reviewing.", "Be strict.", true);
    let turn = open_turn(&h, member);
    h.load_skill(&key, id).unwrap();
    // A failed or stopped turn never reaches the reply. An empty reply posts nothing either.
    assert!(h.post_turn_reply(member, &turn, "  ").unwrap().is_none());
    assert_eq!(tag_rows(&h), 0);

    // Without an active turn there is nothing to record against.
    let (code, other_key, other) = coder(&h);
    let idle = h.turn_start(other).unwrap();
    h.load_skill(&other_key, id).unwrap();
    let reply = h.post_turn_reply(other, &idle, "Done.").unwrap().unwrap();
    assert!(tags(&h, &code, reply).is_empty());
    assert_eq!(tag_rows(&h), 0);
}

#[test]
fn deleting_a_message_removes_its_skill_tags() {
    let h = hub();
    let (_, key, member) = coder(&h);
    let id = add_skill(&h, "Review", "When reviewing.", "Be strict.", true);
    let turn = open_turn(&h, member);
    h.load_skill(&key, id).unwrap();
    let reply = h.post_turn_reply(member, &turn, "Done.").unwrap().unwrap();
    assert_eq!(tag_rows(&h), 1);
    h.conn()
        .execute("DELETE FROM messages WHERE id = ?1", [reply])
        .unwrap();
    assert_eq!(tag_rows(&h), 0);
    assert_eq!(h.skill(id).unwrap().summary.revision, 1, "the skill stays");
}

/// Replace the documents of a skill. Each entry is a name and its text.
fn attach(h: &Hub, id: i64, documents: &[(&str, &str)]) {
    let skill = h.skill(id).unwrap();
    let outcome = h
        .edit_skill(
            id,
            &SkillEdit {
                draft: SkillDraft {
                    name: skill.summary.name,
                    description: skill.summary.description,
                    instructions: skill.instructions,
                    documents: documents
                        .iter()
                        .map(|(name, content)| SkillDocumentInput {
                            name: (*name).into(),
                            content: (*content).into(),
                        })
                        .collect(),
                    scripts: Vec::new(),
                },
                base_revision_id: skill.summary.revision_id,
            },
        )
        .unwrap();
    assert!(
        matches!(outcome, crate::skills::SaveOutcome::Saved { .. }),
        "{outcome:?}"
    );
}

#[test]
fn the_final_reply_names_the_documents_the_agent_received() {
    let h = hub();
    let (code, key, member) = coder(&h);
    let long = "line\n".repeat(10_000);
    let id = add_skill(&h, "Release", "When shipping.", "Use the files.", true);
    attach(
        &h,
        id,
        &[("a.md", "A"), ("long.md", &long), ("unread.md", &long)],
    );
    let plain = add_skill(&h, "Review", "When reviewing.", "Be strict.", true);
    let turn = open_turn(&h, member);
    h.load_skill(&key, id).unwrap();
    h.read_skill_document(&key, id, "long.md", Some(2)).unwrap();
    // Loading the same revision again keeps what the agent already read.
    h.load_skill(&key, id).unwrap();
    h.load_skill(&key, plain).unwrap();
    attach(&h, id, &[]);

    let reply = h
        .post_turn_reply(member, &turn, "Shipped.")
        .unwrap()
        .unwrap();
    let json = serde_json::to_value(h.messages(&code, reply - 1).unwrap().remove(0)).unwrap();
    assert_eq!(
        json["skills"],
        serde_json::json!([
            {"skill_id": id, "revision": 2, "name": "Release", "documents": ["a.md", "long.md"]},
            {"skill_id": plain, "revision": 1, "name": "Review"},
        ])
    );
}

#[test]
fn a_newer_revision_loaded_in_the_turn_drops_the_documents_of_the_older_one() {
    let h = hub();
    let (code, key, member) = coder(&h);
    let id = add_skill(&h, "Release", "When shipping.", "Use the files.", true);
    attach(&h, id, &[("old.md", "Old")]);
    let turn = open_turn(&h, member);
    h.load_skill(&key, id).unwrap();
    attach(&h, id, &[("new.md", "New")]);
    h.load_skill(&key, id).unwrap();

    let reply = h.post_turn_reply(member, &turn, "Done.").unwrap().unwrap();
    let skills = h.messages(&code, reply - 1).unwrap().remove(0).skills;
    assert_eq!(skills.len(), 1);
    assert_eq!(skills[0].revision, 3);
    assert_eq!(skills[0].documents, ["new.md"]);
}

#[test]
fn a_reply_is_not_saved_when_its_documents_cannot_be_recorded() {
    let h = hub();
    let (code, key, member) = coder(&h);
    let id = add_skill(&h, "Release", "When shipping.", "Use the files.", true);
    attach(&h, id, &[("a.md", "A")]);
    let turn = open_turn(&h, member);
    h.load_skill(&key, id).unwrap();
    let before = h.messages(&code, 0).unwrap().len();
    h.conn()
        .execute_batch(
            "CREATE TRIGGER refuse BEFORE INSERT ON message_skill_documents
             BEGIN SELECT RAISE(ABORT, 'refused'); END;",
        )
        .unwrap();
    h.post_turn_reply(member, &turn, "Done.").unwrap_err();
    assert_eq!(h.messages(&code, 0).unwrap().len(), before);
    assert_eq!(tag_rows(&h), 0);
}

#[test]
fn reading_a_script_is_not_recorded_on_the_reply() {
    let h = hub();
    let (code, key, member) = coder(&h);
    let outcome = h
        .create_skill(&SkillDraft {
            name: "Release".into(),
            description: "When shipping.".into(),
            instructions: "Run it.".into(),
            documents: Vec::new(),
            scripts: vec![crate::skills::SkillScriptInput {
                name: "deploy.sh".into(),
                content: "echo deploy".into(),
            }],
        })
        .unwrap();
    let crate::skills::SaveOutcome::Saved { skill } = outcome else {
        panic!("expected Saved, got {outcome:?}");
    };
    let id = skill.summary.id;
    h.set_skill_enabled(id, true).unwrap();
    let turn = open_turn(&h, member);
    h.load_skill(&key, id).unwrap();
    let text = h.read_skill_document(&key, id, "deploy.sh", None).unwrap();
    assert!(text.ends_with("\n\necho deploy"), "{text}");
    let reply = h.post_turn_reply(member, &turn, "Done.").unwrap().unwrap();

    // The skill is tagged, and no document is: the agent received no document.
    assert_eq!(tags(&h, &code, reply), [(id, 1, "Release".to_string())]);
    let rows: i64 = h
        .conn()
        .query_row("SELECT count(*) FROM message_skill_documents", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(rows, 0);
    let documents = h
        .messages(&code, reply - 1)
        .unwrap()
        .remove(0)
        .skills
        .remove(0)
        .documents;
    assert!(documents.is_empty());
}
