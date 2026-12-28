//! The full question of a task that waits for the user.

use super::*;

/// A long reply whose question comes after the text that the task note keeps.
fn long_ask() -> String {
    format!(
        "ASK {}\n\nWhich storage should I use?",
        "I compared the options. ".repeat(20)
    )
}

/// Posts `reply` as the answer of the turn and settles the turn.
fn finish(h: &Hub, worker: i64, turn: &TurnStart, reply: &str) -> i64 {
    let message = h.post_turn_reply(worker, turn, reply).unwrap().unwrap();
    h.settle_task_turn(
        worker,
        Instant::now(),
        false,
        turn,
        Some((reply, Some(message))),
        None,
    )
    .unwrap();
    message
}

fn wait_of(h: &Hub, room: &str) -> serde_json::Value {
    shown(h, room, 0)["wait"].clone()
}

#[test]
fn an_asking_reply_is_kept_in_full_with_its_message_id() {
    crate::keep_debug_callsites_enabled();
    let h = hub();
    let (room, _, worker, key) = assigned_worker(&h, "Code");
    let turn = running_turn(&h, worker, &key);
    let reply = long_ask();

    let capture = tempfile::NamedTempFile::new().unwrap();
    let subscriber = tracing_subscriber::fmt()
        .with_ansi(false)
        .with_max_level(tracing::Level::DEBUG)
        .with_writer(capture.reopen().unwrap())
        .finish();
    let message =
        tracing::subscriber::with_default(subscriber, || finish(&h, worker, &turn, &reply));

    let wait = wait_of(&h, &room);
    assert_eq!(wait["kind"], "user");
    assert_eq!(wait["ask"]["text"], reply.as_str());
    assert_eq!(wait["ask"]["message_id"], message);
    // The short summary stays as it was, and stops before the question.
    let summary = wait["question"].as_str().unwrap();
    assert!(summary.ends_with('…'), "{summary}");

    let log = std::fs::read_to_string(capture.path()).unwrap();
    let line = log
        .lines()
        .find(|line| line.contains("Saved the question of a task"))
        .unwrap_or_else(|| panic!("question log missing from {log:?}"));
    for field in [
        "room=".to_owned(),
        format!("member={worker}"),
        "task=1".to_owned(),
        format!("message_id={message}"),
    ] {
        assert!(line.contains(&field), "missing {field} in {line}");
    }
    assert!(!line.contains("storage"), "{line}");
}

#[test]
fn the_reply_after_a_reported_wait_is_the_question() {
    let h = hub();
    let (room, _, worker, key) = assigned_worker(&h, "Code");
    let turn = running_turn(&h, worker, &key);
    h.update_task(&key, 1, "waiting", Some("user"), Some("Pick a storage"))
        .unwrap();
    assert_eq!(
        wait_of(&h, &room)["ask"],
        serde_json::json!({"text": "Pick a storage", "message_id": null})
    );
    let reply = "Two stores fit. Which one should I use?";
    let message = finish(&h, worker, &turn, reply);

    assert_eq!(
        wait_of(&h, &room)["ask"],
        serde_json::json!({"text": reply, "message_id": message})
    );
}

#[test]
fn a_question_waits_for_the_turn_of_the_assignee_to_end() {
    let h = hub();
    let (room, _, worker, key) = assigned_worker(&h, "Code");
    running_turn(&h, worker, &key);
    h.update_task(&key, 1, "waiting", Some("user"), Some("Pick a storage"))
        .unwrap();
    let set_status = |status: &str| {
        h.conn()
            .execute(
                "UPDATE members SET launched_by_hub = 1, status = ?2 WHERE id = ?1",
                rusqlite::params![worker, status],
            )
            .unwrap();
    };

    set_status("working");
    let wait = wait_of(&h, &room);
    assert_eq!(wait["question"], "Pick a storage");
    assert_eq!(wait["ask"], serde_json::Value::Null);

    set_status("waiting");
    assert_eq!(wait_of(&h, &room)["ask"]["text"], "Pick a storage");
}

#[test]
fn a_later_chat_turn_keeps_the_original_question() {
    let h = hub();
    let (room, _, worker, key) = assigned_worker(&h, "Code");
    let turn = running_turn(&h, worker, &key);
    let reply = long_ask();
    let asked = finish(&h, worker, &turn, &reply);

    h.post_user(&room, "@Codex status?").unwrap();
    let side = running_turn(&h, worker, &key);
    finish(&h, worker, &side, "Still waiting for your choice.");

    let ask = wait_of(&h, &room)["ask"].clone();
    assert_eq!(ask["text"], reply.as_str());
    assert_eq!(ask["message_id"], asked);
}

#[test]
fn a_new_note_replaces_the_kept_reply() {
    let h = hub();
    let (room, _, worker, key) = assigned_worker(&h, "Code");
    let turn = running_turn(&h, worker, &key);
    finish(&h, worker, &turn, "ASK which storage?");

    h.update_task(&key, 1, "waiting", Some("user"), Some("Which region?"))
        .unwrap();

    assert_eq!(
        wait_of(&h, &room)["ask"],
        serde_json::json!({"text": "Which region?", "message_id": null})
    );
}

#[test]
fn a_gate_wait_is_not_a_question() {
    let h = hub();
    let (room, _, master, member, worker) = setup_room(&h);
    let profile = harness_profile(serde_json::json!([{
        "id": "work", "label": "Design", "instructions": "Do work",
        "gates": [{"id": "mock-check", "params": {"mode": "user"}}]
    }]));
    h.create_profile_tasks(&master, &profile).unwrap();
    h.dispatch_for_test(&room);
    let turn = running_turn(&h, member, &worker);
    h.update_task(&worker, 1, "done", None, Some("Note"))
        .unwrap();
    finish(&h, member, &turn, "DONE work finished");

    let wait = wait_of(&h, &room);
    assert_eq!(wait["kind"], "user");
    assert_eq!(wait["ask"], serde_json::Value::Null);
    assert_eq!(kept_questions(&h), 0);
}

#[tokio::test]
async fn deleting_a_room_removes_its_kept_questions() {
    let h = std::sync::Arc::new(hub());
    let (room, _, worker, key) = assigned_worker(&h, "Code");
    let turn = running_turn(&h, worker, &key);
    finish(&h, worker, &turn, "ASK which storage?");
    assert_eq!(kept_questions(&h), 1);

    h.delete_room(&room).await.unwrap();

    assert_eq!(kept_questions(&h), 0);
}

fn kept_questions(h: &Hub) -> i64 {
    h.conn()
        .query_row(
            "SELECT count(*) FROM settings WHERE key LIKE 'task_question:%'",
            [],
            |r| r.get(0),
        )
        .unwrap()
}
