use super::*;

#[test]
fn upgrades_v30_and_both_v31_schemas() {
    for (version, has_usage, has_linked_file) in
        [(30, false, false), (31, true, false), (31, false, true)]
    {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE members (id INTEGER PRIMARY KEY);
             INSERT INTO members VALUES (1);
             CREATE TABLE attachments (id INTEGER PRIMARY KEY);
             INSERT INTO attachments VALUES (1);",
        )
        .unwrap();
        conn.pragma_update(None, "user_version", version).unwrap();
        if has_usage {
            conn.execute_batch(TURN_USAGE_SQL).unwrap();
            conn.execute_batch(
                "INSERT INTO turn_usage(id, member_id, room_id, provider, status, source)
                 VALUES (1, 1, 1, 'codex', 'ok', 'fixture');",
            )
            .unwrap();
        }
        if has_linked_file {
            conn.execute_batch(
                "ALTER TABLE attachments ADD COLUMN linked INTEGER NOT NULL DEFAULT 0;
                 UPDATE attachments SET linked = 1;",
            )
            .unwrap();
        }

        run_migrations(&conn, version, SCHEMA_VERSION).unwrap();

        let linked: bool = conn
            .query_row("SELECT linked FROM attachments WHERE id = 1", [], |row| {
                row.get(0)
            })
            .unwrap();
        let usage_rows: i64 = conn
            .query_row("SELECT count(*) FROM turn_usage", [], |row| row.get(0))
            .unwrap();
        let new_version: i64 = conn
            .pragma_query_value(None, "user_version", |row| row.get(0))
            .unwrap();
        assert_eq!(linked, has_linked_file);
        assert_eq!(usage_rows, i64::from(has_usage));
        assert_eq!(new_version, SCHEMA_VERSION);
    }
}

/// A current database taken back to the shape it had at v35, before the Skills library.
fn database_at_v35() -> Connection {
    let conn = open_in_memory().unwrap();
    conn.execute_batch(
        "DROP TABLE message_skill_documents;
         DROP TABLE skill_revision_files;
         DROP TABLE skill_blobs;
         DROP TABLE message_skills;
         DROP TABLE skill_revisions;
         DROP TABLE skills;
         INSERT INTO rooms(id, code, name) VALUES (1, 'aaa', 'Old room');",
    )
    .unwrap();
    conn.pragma_update(None, "user_version", 35).unwrap();
    assert!(!has_column(&conn, "skills", "id").unwrap());
    conn
}

fn user_version(conn: &Connection) -> i64 {
    conn.pragma_query_value(None, "user_version", |r| r.get(0))
        .unwrap()
}

#[test]
fn upgrades_v35_to_the_skills_library() {
    let fresh = open_in_memory().unwrap();
    for (table, column) in [
        ("skills", "enabled"),
        ("skill_revisions", "description"),
        ("message_skills", "message_id"),
        ("message_skills", "skill_revision_id"),
    ] {
        assert!(
            has_column(&fresh, table, column).unwrap(),
            "{table}.{column}"
        );
    }

    let conn = database_at_v35();
    run_migrations(&conn, 35, SCHEMA_VERSION).unwrap();

    assert_eq!(user_version(&conn), 40);
    assert_eq!(SCHEMA_VERSION, 40);
    for (table, column) in [
        ("skills", "current_revision_id"),
        ("skills", "archived_at"),
        ("skills", "enabled"),
        ("skill_revisions", "instructions"),
        ("skill_revisions", "description"),
        ("message_skills", "message_id"),
    ] {
        assert!(
            has_column(&conn, table, column).unwrap(),
            "{table}.{column}"
        );
    }
    let room: String = conn
        .query_row("SELECT name FROM rooms WHERE id = 1", [], |r| r.get(0))
        .unwrap();
    assert_eq!(room, "Old room");
    conn.execute_batch(
        "INSERT INTO skills DEFAULT VALUES;
         INSERT INTO skill_revisions(skill_id, revision, name, instructions)
           VALUES (1, 1, 'Skill', 'Text');
         UPDATE skills SET current_revision_id = 1 WHERE id = 1;",
    )
    .unwrap();
    let (enabled, description): (bool, String) = conn
        .query_row(
            "SELECT s.enabled, r.description FROM skills s
             JOIN skill_revisions r ON r.id = s.current_revision_id",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert!(!enabled && description.is_empty());
}

#[test]
fn upgrades_v36_keeping_skills_off_with_an_empty_description() {
    let conn = database_at_v35();
    conn.execute_batch(include_str!("../../../../../db/migrations/036_skills.sql"))
        .unwrap();
    conn.pragma_update(None, "user_version", 36).unwrap();
    conn.execute_batch(
        "INSERT INTO skills(id, archived_at, created_at) VALUES (1, NULL, 100), (2, 150, 110);
         INSERT INTO skill_revisions(id, skill_id, revision, name, instructions, created_at)
           VALUES (1, 1, 1, 'Review', 'First text', 200),
                  (2, 1, 2, 'Review PRs', 'Second text', 300),
                  (3, 2, 1, 'Old', 'Archived text', 250);
         UPDATE skills SET current_revision_id = 2 WHERE id = 1;
         UPDATE skills SET current_revision_id = 3 WHERE id = 2;",
    )
    .unwrap();
    assert!(!has_column(&conn, "skills", "enabled").unwrap());

    run_migrations(&conn, 36, SCHEMA_VERSION).unwrap();

    assert_eq!(user_version(&conn), SCHEMA_VERSION);
    let skills: Vec<(i64, i64, bool, Option<i64>, i64)> = conn
        .prepare("SELECT id, current_revision_id, enabled, archived_at, created_at FROM skills ORDER BY id")
        .unwrap()
        .query_map([], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
        })
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(
        skills,
        [(1, 2, false, None, 100), (2, 3, false, Some(150), 110)],
        "every skill keeps its pointer and archive state and starts off"
    );
    let revisions: Vec<(i64, i64, String, String, String, i64)> = conn
        .prepare(
            "SELECT id, revision, name, description, instructions, created_at
             FROM skill_revisions ORDER BY id",
        )
        .unwrap()
        .query_map([], |r| {
            Ok((
                r.get(0)?,
                r.get(1)?,
                r.get(2)?,
                r.get(3)?,
                r.get(4)?,
                r.get(5)?,
            ))
        })
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    let revision = |id, number, name: &str, text: &str, at| {
        (
            id,
            number,
            name.to_string(),
            String::new(),
            text.to_string(),
            at,
        )
    };
    assert_eq!(
        revisions,
        [
            revision(1, 1, "Review", "First text", 200),
            revision(2, 2, "Review PRs", "Second text", 300),
            revision(3, 1, "Old", "Archived text", 250),
        ]
    );
    // The new table works and its rows follow their message.
    conn.execute_batch(
        "INSERT INTO messages(id, room_id, body) VALUES (1, 1, 'Reply');
         INSERT INTO message_skills(message_id, skill_revision_id) VALUES (1, 2);",
    )
    .unwrap();
    assert!(
        conn.execute("UPDATE skills SET enabled = 2 WHERE id = 1", [])
            .is_err(),
        "enabled accepts only 0 and 1"
    );
    conn.execute("DELETE FROM messages WHERE id = 1", [])
        .unwrap();
    let tags: i64 = conn
        .query_row("SELECT count(*) FROM message_skills", [], |r| r.get(0))
        .unwrap();
    assert_eq!(tags, 0);
}

#[test]
fn schema_applies_and_seeds_roles() {
    let conn = open_in_memory().unwrap();
    let n: i64 = conn
        .query_row("SELECT count(*) FROM roles", [], |r| r.get(0))
        .unwrap();
    assert_eq!(n, ROLES.len() as i64);
}

#[test]
fn schema_applies_and_seeds_labels() {
    let conn = open_in_memory().unwrap();
    let rows: Vec<(String, i64, i64, String)> = conn
        .prepare("SELECT name, builtin, writes_code, instructions FROM labels ORDER BY id")
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(rows.len(), 6);
    assert_eq!(
        rows.iter().map(|r| r.0.as_str()).collect::<Vec<_>>(),
        [
            "Planning",
            "Code",
            "Design",
            "Design review",
            "Code review",
            "Testing"
        ]
    );
    for (name, builtin, writes_code, instructions) in &rows {
        assert_eq!(*builtin, 1, "{name} should be built in");
        assert!(
            !instructions.trim().is_empty(),
            "{name} has no instructions"
        );
        assert_eq!(
            *writes_code,
            i64::from(name == "Code"),
            "{name} sai writes_code"
        );
    }
    // Repeated seeding preserves custom labels and avoids duplicates.
    conn.execute(
            "INSERT INTO labels(name, builtin, writes_code, instructions) VALUES ('Custom', 0, 0, 'custom')",
            [],
        )
        .unwrap();
    seed_labels(&conn).unwrap();
    let total: i64 = conn
        .query_row("SELECT count(*) FROM labels", [], |r| r.get(0))
        .unwrap();
    assert_eq!(total, 7);
    let custom: String = conn
        .query_row(
            "SELECT instructions FROM labels WHERE name = 'custom'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(custom, "custom");
}

fn v28_schema() -> String {
    let start = SCHEMA.find("CREATE TABLE plan_harness (").unwrap();
    let end = SCHEMA.find("CREATE TABLE task_quota_failures (").unwrap();
    format!("{}{}", &SCHEMA[..start], &SCHEMA[end..]).replace("  step_id TEXT,", "")
}

#[test]
fn migrates_v28_without_attaching_existing_tasks_to_a_profile() {
    let conn = Connection::open_in_memory().unwrap();
    conn.execute_batch(&v28_schema()).unwrap();
    seed_labels(&conn).unwrap();
    conn.execute_batch(
        "INSERT INTO rooms(id, code, name, flow) VALUES (1, 'old', 'Old room', 'labels');
         INSERT INTO members(id, room_id, app, label, session_key)
             VALUES (1, 1, 'codex', 'Coder', 'old');
         INSERT INTO plans(id, room_id) VALUES (1, 1);
         INSERT INTO tasks(id, plan_id, member_id, label_id, title, status)
             SELECT 1, 1, 1, id, 'Existing work', 'done' FROM labels WHERE name = 'Code';
         PRAGMA user_version = 28;",
    )
    .unwrap();
    let conn = prepare(conn).unwrap();
    assert_schema_is_current(&conn);
    let stored: (String, Option<String>, i64) = conn
        .query_row(
            "SELECT status, step_id, (SELECT count(*) FROM plan_harness) FROM tasks WHERE id = 1",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .unwrap();
    assert_eq!(stored, ("done".into(), None, 0));
}

#[test]
fn migrates_v27_recovers_a_delivered_request_without_consuming_an_unread_one() {
    let conn = open_in_memory().unwrap();
    conn.execute_batch(
        "INSERT INTO rooms(id, code, name) VALUES (1, 'test', 'Test');
         INSERT INTO members(id, room_id, app, session_key, label, status, launched_by_hub)
             VALUES (1, 1, 'claude_code', 'test', 'Claude', 'working', 1);
         INSERT INTO messages(id, room_id, body) VALUES (1, 1, 'Read'), (2, 1, 'Unread');
         INSERT INTO inbox(member_id, message_id, delivered_at)
             VALUES (1, 1, unixepoch()), (1, 2, NULL);
         DROP INDEX idx_inbox_turn_read;
         ALTER TABLE inbox DROP COLUMN turn_read_mark;
         PRAGMA user_version = 27;",
    )
    .unwrap();

    let conn = prepare(conn).unwrap();
    let rows = conn
        .prepare("SELECT turn_read_mark, delivered_at IS NULL FROM inbox ORDER BY message_id")
        .unwrap()
        .query_map([], |row| {
            Ok((row.get::<_, Option<i64>>(0)?, row.get::<_, bool>(1)?))
        })
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    assert_eq!(rows, [(Some(1), false), (None, true)]);
}

#[test]
fn migrates_v29_without_enabling_software_checks_for_existing_tasks() {
    let conn = Connection::open_in_memory().unwrap();
    conn.execute_batch(SCHEMA).unwrap();
    seed_labels(&conn).unwrap();
    conn.execute_batch(
        "DROP TABLE software_reviews;
         DROP TABLE software_task_checks;
         INSERT INTO rooms(id, code, name, flow) VALUES (1, 'old', 'Old room', 'labels');
         INSERT INTO members(id, room_id, app, label, session_key)
             VALUES (1, 1, 'codex', 'Coder', 'old');
         INSERT INTO plans(id, room_id) VALUES (1, 1);
         INSERT INTO tasks(id, plan_id, member_id, label_id, title, status)
             SELECT 1, 1, 1, id, 'Existing work', 'queued' FROM labels WHERE name = 'Code';
         PRAGMA user_version = 29;",
    )
    .unwrap();
    let conn = prepare(conn).unwrap();
    assert_schema_is_current(&conn);
    let hub = crate::hub::Hub::new(conn, "http://127.0.0.1:7777");
    assert!(
        hub.update_task("old", 1, "done", None, None)
            .unwrap()
            .contains("to done")
    );
}

#[test]
fn migrates_v25_preserving_existing_assignments_without_inventing_quotas() {
    let conn = Connection::open_in_memory().unwrap();
    conn.execute_batch(SCHEMA).unwrap();
    seed_labels(&conn).unwrap();
    conn.execute_batch(
        "DROP TABLE task_quota_failures;
         DROP INDEX idx_members_quota;
         ALTER TABLE members DROP COLUMN quota_until;
         ALTER TABLE tasks DROP COLUMN provider_pinned;
         INSERT INTO rooms(id, code, name, flow) VALUES (1, 'old', 'Old room', 'labels');
         INSERT INTO members(id, room_id, app, label, session_key)
             VALUES (1, 1, 'codex', 'Coder', 'old');
         INSERT INTO plans(id, room_id) VALUES (1, 1);
         INSERT INTO tasks(id, plan_id, member_id, label_id, title)
             SELECT 1, 1, 1, id, 'Existing work' FROM labels WHERE name = 'Code';
         PRAGMA user_version = 25;",
    )
    .unwrap();
    let conn = prepare(conn).unwrap();
    assert_schema_is_current(&conn);
    let stored = conn
        .query_row(
            "SELECT t.member_id, t.provider_pinned, m.quota_until
         FROM tasks t JOIN members m ON m.id = t.member_id WHERE t.id = 1",
            [],
            |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, bool>(1)?,
                    row.get::<_, Option<i64>>(2)?,
                ))
            },
        )
        .unwrap();
    assert_eq!(stored, (1, true, None));
    let attempts: i64 = conn
        .query_row("SELECT count(*) FROM task_quota_failures", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(attempts, 0);
}

#[test]
fn migrates_v24_without_inventing_history_for_existing_tasks() {
    let conn = Connection::open_in_memory().unwrap();
    conn.execute_batch(SCHEMA).unwrap();
    seed_labels(&conn).unwrap();
    conn.execute_batch(
        "DROP TABLE task_stage_history;
         INSERT INTO rooms(id, code, name, flow) VALUES (1, 'old', 'Old room', 'labels');
         INSERT INTO members(id, room_id, app, label, session_key)
             VALUES (1, 1, 'codex', 'Coder', 'old');
         INSERT INTO plans(id, room_id) VALUES (1, 1);
         INSERT INTO tasks(id, plan_id, member_id, label_id, title, status)
             SELECT 1, 1, 1, id, 'Existing work', 'queued' FROM labels WHERE name = 'Code';
         PRAGMA user_version = 24;",
    )
    .unwrap();
    let conn = prepare(conn).unwrap();
    assert_schema_is_current(&conn);
    let (status, records): (String, i64) = conn
        .query_row(
            "SELECT status, (SELECT count(*) FROM task_stage_history)
             FROM tasks WHERE id = 1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!((status.as_str(), records), ("queued", 0));
}

#[test]
fn migrates_v22_permission_task() {
    let conn = Connection::open_in_memory().unwrap();
    conn.execute_batch(SCHEMA).unwrap();
    conn.execute_batch(
        "ALTER TABLE permission_requests DROP COLUMN task_id; PRAGMA user_version=22;",
    )
    .unwrap();
    let conn = prepare(conn).unwrap();
    assert!(has_column(&conn, "permission_requests", "task_id").unwrap());
}

#[test]
fn migrates_v21_permission_delivery() {
    let conn = Connection::open_in_memory().unwrap();
    conn.execute_batch(SCHEMA).unwrap();
    conn.execute_batch(
        "ALTER TABLE permission_requests DROP COLUMN delivery; PRAGMA user_version=21;",
    )
    .unwrap();
    let conn = prepare(conn).unwrap();
    assert!(has_column(&conn, "permission_requests", "delivery").unwrap());
}

#[test]
fn migrates_v19_rooms_without_selecting_a_new_permission_mode() {
    let conn = Connection::open_in_memory().unwrap();
    conn.execute_batch(SCHEMA).unwrap();
    conn.execute_batch(
        "ALTER TABLE rooms DROP COLUMN plan_follow_up_required;
             ALTER TABLE rooms DROP COLUMN permission_mode;
             INSERT INTO rooms(code, name, mode) VALUES ('one', 'Review room', 'review'),
                 ('two', 'Auto room', 'auto');
             PRAGMA user_version = 19;",
    )
    .unwrap();
    let conn = prepare(conn).unwrap();
    let rooms = conn
        .prepare("SELECT mode, permission_mode FROM rooms ORDER BY id")
        .unwrap()
        .query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?))
        })
        .unwrap()
        .collect::<rusqlite::Result<Vec<_>>>()
        .unwrap();
    assert_eq!(rooms, [("review".into(), None), ("auto".into(), None)]);
    assert_eq!(
        conn.pragma_query_value(None, "user_version", |row| row.get::<_, i64>(0))
            .unwrap(),
        SCHEMA_VERSION
    );
}

#[test]
fn migrates_v20_rooms_with_an_unread_plan_wake() {
    let conn = Connection::open_in_memory().unwrap();
    let legacy_schema = SCHEMA.replace(
        "CHECK (permission_mode IN ('auto','manual','accept_edits'))",
        "CHECK (permission_mode IN ('auto','manual','accept_edits','plan'))",
    );
    conn.execute_batch(&legacy_schema).unwrap();
    conn.execute_batch(
        "ALTER TABLE rooms DROP COLUMN plan_follow_up_required;
             INSERT INTO rooms(id, code, name, permission_mode) VALUES
                 (1, 'awaiting', 'Awaiting follow-up', 'auto'),
                 (2, 'planning', 'Still planning', 'plan'),
                 (3, 'done', 'Wake already delivered', 'accept_edits');
             INSERT INTO members(id, room_id, app, label, session_key, launched_by_hub, status)
                 SELECT id, id, 'codex', 'Coder', code, 1, 'waiting' FROM rooms;
             INSERT INTO messages(id, room_id, body)
                 SELECT id, id, 'Plan prompt' FROM rooms;
             INSERT INTO inbox(member_id, message_id, wake, delivered_at) VALUES
                 (1, 1, 3, NULL), (2, 2, 2, NULL), (3, 3, 3, 1);
             PRAGMA user_version = 20;",
    )
    .unwrap();
    let conn = prepare(conn).unwrap();
    let rooms: Vec<(String, i64)> = conn
        .prepare("SELECT permission_mode, plan_follow_up_required FROM rooms ORDER BY id")
        .unwrap()
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    assert_eq!(
        rooms,
        [
            ("auto".into(), 0),
            ("auto".into(), 0),
            ("accept_edits".into(), 0),
        ]
    );
    let wakes: Vec<i64> = conn
        .prepare("SELECT wake FROM inbox ORDER BY member_id")
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    assert_eq!(wakes, [1, 1, 3]);
}

#[test]
fn migrates_v23_removes_plan_mode() {
    let conn = Connection::open_in_memory().unwrap();
    let legacy_schema = SCHEMA.replace(
        "CHECK (permission_mode IN ('auto','manual','accept_edits'))",
        "CHECK (permission_mode IN ('auto','manual','accept_edits','plan'))",
    );
    conn.execute_batch(&legacy_schema).unwrap();
    conn.execute_batch(
        "INSERT INTO rooms(id, code, name, permission_mode, plan_follow_up_required) VALUES
                 (1, 'p1', 'Plan room', 'plan', 0),
                 (2, 'p2', 'Follow-up room', 'auto', 1);
             INSERT INTO members(id, room_id, app, label, session_key, launched_by_hub, status)
                 SELECT id, id, 'codex', 'Coder', code, 1, 'waiting' FROM rooms;
             INSERT INTO messages(id, room_id, body)
                 SELECT id, id, 'Hello' FROM rooms;
             INSERT INTO inbox(member_id, message_id, wake, delivered_at) VALUES
                 (1, 1, 2, NULL), (2, 2, 3, NULL);
             PRAGMA user_version = 23;",
    )
    .unwrap();
    let conn = prepare(conn).unwrap();
    let rooms: Vec<(String, i64)> = conn
        .prepare("SELECT permission_mode, plan_follow_up_required FROM rooms ORDER BY id")
        .unwrap()
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    assert_eq!(rooms, [("auto".into(), 0), ("auto".into(), 0)]);
    let wakes: Vec<i64> = conn
        .prepare("SELECT wake FROM inbox ORDER BY member_id")
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    assert_eq!(wakes, [1, 1]);
    assert!(
        conn.execute(
            "INSERT INTO rooms(code, name, permission_mode) VALUES ('bad', 'Bad', 'plan')",
            [],
        )
        .is_ok(),
        "legacy v23 table keeps its original CHECK constraint while new rows use auto"
    );
    let fresh = open_in_memory().unwrap();
    assert!(
        fresh
            .execute(
                "INSERT INTO rooms(code, name, permission_mode) VALUES ('bad', 'Bad', 'plan')",
                [],
            )
            .is_err(),
        "fresh v24 schema rejects plan permission_mode"
    );
}

#[test]
fn migrates_v15_database_keeps_data() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("v15.db");
    {
        let conn = Connection::open(&path).unwrap();
        let v15 = SCHEMA
            .replace("\r\n", "\n")
            .replace(
                "  flow        TEXT NOT NULL DEFAULT 'roles' CHECK (flow IN ('roles','labels')),\n",
                "",
            )
            .replace("  master_member_id INTEGER,\n", "")
            .replace(
                "  task_id     INTEGER REFERENCES tasks(id) ON DELETE SET NULL,\n",
                "",
            );
        let cut = v15.find("CREATE TABLE labels (").unwrap();
        let end = v15.find("CREATE TABLE room_notes (").unwrap();
        let v15 = format!("{}{}", &v15[..cut], &v15[end..]);
        conn.execute_batch(&v15).unwrap();
        conn.pragma_update(None, "user_version", 15).unwrap();
        assert!(!has_column(&conn, "rooms", "flow").unwrap());
        assert!(
            conn.prepare("SELECT 1 FROM labels").is_err(),
            "the v15 fixture should have no labels table"
        );
        conn.execute_batch(
            "INSERT INTO rooms(id, code, name) VALUES (1, 'aaa', 'Old room');
                 INSERT INTO members(id, room_id, app, label, session_key, status)
                   VALUES (1, 1, 'claude_code', 'Claude Code 1', 'sk_1', 'waiting');
                 INSERT INTO messages(id, room_id, member_id, body)
                   VALUES (1, 1, 1, 'hello');",
        )
        .unwrap();
    }
    let conn = open(&path).unwrap();
    let v: i64 = conn
        .pragma_query_value(None, "user_version", |r| r.get(0))
        .unwrap();
    assert_eq!(v, SCHEMA_VERSION);
    assert!(has_column(&conn, "rooms", "flow").unwrap());
    assert!(has_column(&conn, "rooms", "master_member_id").unwrap());
    assert!(has_column(&conn, "messages", "task_id").unwrap());
    assert!(has_column(&conn, "tasks", "result_msg_id").unwrap());

    let (name, flow, master): (String, String, Option<i64>) = conn
        .query_row(
            "SELECT name, flow, master_member_id FROM rooms WHERE id = 1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap();
    assert_eq!(name, "Old room");
    assert_eq!(flow, "roles");
    assert_eq!(master, None);

    let member_label: String = conn
        .query_row("SELECT label FROM members WHERE id = 1", [], |r| r.get(0))
        .unwrap();
    assert_eq!(member_label, "Claude Code 1");

    let (body, task_id): (String, Option<i64>) = conn
        .query_row("SELECT body, task_id FROM messages WHERE id = 1", [], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })
        .unwrap();
    assert_eq!(body, "hello");
    assert_eq!(task_id, None);

    let label_count: i64 = conn
        .query_row("SELECT count(*) FROM labels WHERE builtin = 1", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(label_count, 6);

    for t in ["labels", "member_labels", "plans", "tasks", "task_deps"] {
        conn.query_row(&format!("SELECT count(*) FROM {t}"), [], |r| {
            r.get::<_, i64>(0)
        })
        .unwrap();
    }
    let fk_errors: i64 = conn
        .query_row("SELECT count(*) FROM pragma_foreign_key_check", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(fk_errors, 0);
}

#[test]
fn migrates_v5_database() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("v5.db");
    {
        let conn = Connection::open(&path).unwrap();
        // Derive the v5 fixture from the current schema using SQL declarations.
        let v5: String = SCHEMA
            .split_inclusive('\n')
            .filter(|line| !line.starts_with("  git_branch ") && !line.starts_with("  effort "))
            .collect();
        let cut = v5.find("CREATE TABLE attachments (").unwrap();
        let end = v5.find("CREATE TABLE settings (").unwrap();
        let v5 = format!("{}{}", &v5[..cut], &v5[end..]);
        conn.execute_batch(&v5).unwrap();
        assert!(!has_column(&conn, "members", "git_branch").unwrap());
        assert!(!has_column(&conn, "members", "effort").unwrap());
        conn.pragma_update(None, "user_version", 5).unwrap();
    }
    let conn = open(&path).unwrap();
    let v: i64 = conn
        .pragma_query_value(None, "user_version", |r| r.get(0))
        .unwrap();
    assert_eq!(v, SCHEMA_VERSION);
    conn.execute("UPDATE members SET git_branch = 'x'", [])
        .unwrap();
    conn.query_row("SELECT count(*) FROM permission_rules", [], |r| {
        r.get::<_, i64>(0)
    })
    .unwrap();
    let n: i64 = conn
        .query_row(
            "SELECT count(*) FROM roles WHERE name = 'Designer'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(n, 1);
}

#[test]
fn migrates_v7_database() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("v7.db");
    {
        let conn = Connection::open(&path).unwrap();
        // The v7 schema predates the permission request and rule tables.
        let cut = SCHEMA.find("CREATE TABLE permission_requests (").unwrap();
        let end = SCHEMA.find("CREATE TABLE settings (").unwrap();
        let v7 = format!("{}{}", &SCHEMA[..cut], &SCHEMA[end..]);
        conn.execute_batch(&v7).unwrap();
        conn.pragma_update(None, "user_version", 7).unwrap();
        assert!(
            conn.prepare("SELECT 1 FROM permission_requests").is_err(),
            "the v7 fixture should have no permissions tables"
        );
    }
    let conn = open(&path).unwrap();
    let v: i64 = conn
        .pragma_query_value(None, "user_version", |r| r.get(0))
        .unwrap();
    assert_eq!(v, SCHEMA_VERSION);
    for t in ["permission_requests", "permission_rules"] {
        conn.query_row(&format!("SELECT count(*) FROM {t}"), [], |r| {
            r.get::<_, i64>(0)
        })
        .unwrap();
    }
}

#[test]
fn migrates_v8_database_revokes_bare_tool_rules() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("v8.db");
    {
        let conn = open(&path).unwrap();
        conn.pragma_update(None, "user_version", 8).unwrap();
        conn.execute_batch(
                "INSERT INTO projects(id, name, folder) VALUES (1, 'p', 'C:/p'), (2, 'q', 'C:/q'), (3, 'r', 'C:/r');
                 INSERT INTO rooms(id, code, project_id, name) VALUES (1, 'aaa', 1, 'Open'), (2, 'bbb', 2, 'Other'), (3, 'ccc', 3, 'Closed');
                 INSERT INTO permission_rules(project_id, provider, rule, scope) VALUES
                   (1, 'claude_code', 'PowerShell', 'always'),
                   (1, 'claude_code', 'PowerShell', 'once'),
                   (1, 'claude_code', 'PowerShell(git status:*)', 'always'),
                   (1, 'claude_code', 'WebFetch', 'always'),
                   (1, 'antigravity', 'command(git)', 'always'),
                   (3, 'claude_code', 'PowerShell', 'always');",
            )
            .unwrap();
        conn.execute("UPDATE rooms SET status='closed' WHERE id=3", [])
            .unwrap();
    }
    let conn = open(&path).unwrap();
    let v: i64 = conn
        .pragma_query_value(None, "user_version", |r| r.get(0))
        .unwrap();
    assert_eq!(v, SCHEMA_VERSION);
    let rules: Vec<String> = conn
        .prepare("SELECT rule FROM permission_rules ORDER BY id")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(
        rules,
        ["PowerShell(git status:*)", "WebFetch", "command(git)"]
    );
    // Notify the affected project's open room. If only a closed room remains, notify that room.
    let events: Vec<(i64, String)> = conn
        .prepare("SELECT room_id, body FROM messages WHERE kind='event'")
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    let mut rooms: Vec<i64> = events.iter().map(|e| e.0).collect();
    rooms.sort();
    assert_eq!(rooms, [1, 3], "{events:?}");
    assert!(
        events.iter().all(|e| e.1.contains("PowerShell")),
        "{events:?}"
    );
}

#[test]
fn upgrades_stock_designer_instructions_only() {
    let conn = open_in_memory().unwrap();
    let new: String = conn
        .query_row(
            "SELECT instructions FROM roles WHERE name='Designer'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert!(new.contains(".strix/canvas/"));
    let (_, old) = OLD_INSTRUCTIONS
        .iter()
        .find(|(id, text)| *id == "designer" && !text.contains(".strix/canvas/"))
        .unwrap();
    conn.execute(
        "UPDATE roles SET instructions=?1 WHERE name='Designer'",
        [old],
    )
    .unwrap();
    seed_roles(&conn).unwrap();
    let after: String = conn
        .query_row(
            "SELECT instructions FROM roles WHERE name='Designer'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(after, new);
    // An edited role can intentionally use the previous stock instructions.
    conn.execute(
        "UPDATE roles SET instructions=?1, edited=1 WHERE name='Designer'",
        [old],
    )
    .unwrap();
    seed_roles(&conn).unwrap();
    let kept: String = conn
        .query_row(
            "SELECT instructions FROM roles WHERE name='Designer'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(kept, *old);
}

#[test]
fn adds_design_kit_rule_to_stock_designer_and_design_label() {
    let conn = open_in_memory().unwrap();
    let designer = |conn: &Connection| -> String {
        conn.query_row(
            "SELECT instructions FROM roles WHERE template_id='designer'",
            [],
            |r| r.get(0),
        )
        .unwrap()
    };
    assert!(designer(&conn).ends_with(crate::design_rules::DESIGN_KIT_RULE));
    let label: String = conn
        .query_row(
            "SELECT instructions FROM labels WHERE name='Design'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert!(label.ends_with(crate::design_rules::DESIGN_KIT_RULE));

    // The instructions shipped before the kit rule upgrade unless the user edited them.
    let (_, pre_kit) = OLD_INSTRUCTIONS
        .iter()
        .find(|(id, text)| *id == "designer" && text.starts_with("You are the Designer."))
        .unwrap();
    let set = |edited: i64| {
        conn.execute(
            "UPDATE roles SET instructions=?1, edited=?2 WHERE template_id='designer'",
            params![pre_kit, edited],
        )
        .unwrap();
        seed_roles(&conn).unwrap();
    };
    set(0);
    assert!(designer(&conn).ends_with(crate::design_rules::DESIGN_KIT_RULE));
    set(1);
    assert_eq!(designer(&conn), *pre_kit);
}

#[test]
fn reopening_keeps_data() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a.db");
    open(&path)
        .unwrap()
        .execute("INSERT INTO settings VALUES ('k','v')", [])
        .unwrap();
    let conn = open(&path).unwrap();
    let v: String = conn
        .query_row("SELECT value FROM settings WHERE key='k'", [], |r| r.get(0))
        .unwrap();
    assert_eq!(v, "v");
}

#[test]
fn reopening_refreshes_stock_handoff_instructions() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("roles.db");
    {
        let conn = open(&path).unwrap();
        conn.execute(
            "UPDATE roles SET instructions = ?1 WHERE template_id = 'architect'",
            [ARCHITECT_WITH_HANDOFF],
        )
        .unwrap();
        conn.execute(
            "UPDATE labels SET instructions = 'previous stock text' WHERE name = 'Code'",
            [],
        )
        .unwrap();
    }

    let conn = open(&path).unwrap();
    let instructions: String = conn
        .query_row(
            "SELECT instructions FROM roles WHERE template_id = 'architect'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(
        instructions,
        ROLES
            .iter()
            .find(|r| r.template == "architect")
            .unwrap()
            .instructions
    );
    let instructions: String = conn
        .query_row(
            "SELECT instructions FROM labels WHERE name = 'Code'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(
        instructions,
        LABELS
            .iter()
            .find(|l| l.name == "Code")
            .unwrap()
            .instructions
    );
}

#[test]
fn migrates_v11_database_adds_wake_error() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("v11.db");
    {
        let conn = open(&path).unwrap();
        conn.execute_batch(
            "ALTER TABLE members DROP COLUMN wake_error;
                 ALTER TABLE members DROP COLUMN wake_error_at;",
        )
        .unwrap();
        conn.pragma_update(None, "user_version", 11).unwrap();
    }
    let conn = open(&path).unwrap();
    let v: i64 = conn
        .pragma_query_value(None, "user_version", |r| r.get(0))
        .unwrap();
    assert_eq!(v, SCHEMA_VERSION);
    assert!(has_column(&conn, "members", "wake_error").unwrap());
    assert!(has_column(&conn, "members", "wake_error_at").unwrap());
}

#[test]
fn migrates_v12_database_adds_idle_columns() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("v12.db");
    {
        let conn = open(&path).unwrap();
        conn.execute_batch(
            "ALTER TABLE members DROP COLUMN idle_since;
                 ALTER TABLE members DROP COLUMN slept_at;",
        )
        .unwrap();
        conn.pragma_update(None, "user_version", 12).unwrap();
    }
    let conn = open(&path).unwrap();
    let v: i64 = conn
        .pragma_query_value(None, "user_version", |r| r.get(0))
        .unwrap();
    assert_eq!(v, SCHEMA_VERSION);
    assert!(has_column(&conn, "members", "idle_since").unwrap());
    assert!(has_column(&conn, "members", "slept_at").unwrap());
}

#[test]
fn migrates_v13_database_removes_secretary() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("v13.db");
    let old_researcher = "Bạn là Researcher. Tìm hiểu câu hỏi được giao trong code và tài liệu, so sánh phương án, nêu rõ điều đã kiểm chứng và điều còn đoán. Không sửa code. Ghi kết quả dài vào file rồi gửi đường dẫn; kết luận cần giữ thì ghi bằng hub_note.";
    {
        let conn = open(&path).unwrap();
        conn.execute_batch(
                "INSERT INTO roles(id, name, icon, color, template_id, instructions)
                   VALUES (50, 'Secretary', 'notes', 'accent', 'secretary', 'old');
                 INSERT INTO projects(id, name, folder) VALUES (1, 'p', 'C:/p');
                 INSERT INTO rooms(id, code, project_id, name, summary) VALUES (1, 'aaa', 1, 'Open', 'old summary');
                 -- 1: Hub secretary, 2: agent assigned the secretary role, 3: Coder.
                 INSERT INTO members(id, room_id, app, label, session_key, role_id, observer, launched_by_hub, status) VALUES
                   (1, 1, 'secretary', 'Secretary', 'mk_s', 50, 1, 1, 'waiting'),
                   (2, 1, 'claude_code', 'Claude Code 1', 'mk_a', 50, 1, 1, 'waiting'),
                   (3, 1, 'claude_code', 'Claude Code 2', 'mk_c', (SELECT id FROM roles WHERE name = 'Coder'), 0, 1, 'waiting');
                 UPDATE rooms SET secretary_member_id = 1 WHERE id = 1;
                 INSERT INTO messages(id, room_id, member_id, kind, to_role_id, body) VALUES
                   (1, 1, 3, 'handoff', 50, 'handoff proposal'),
                   (2, 1, 1, 'handoff', NULL, 'delegated on your behalf');
                 INSERT INTO inbox(member_id, message_id, wake) VALUES (1, 1, 0), (3, 2, 1);
                 INSERT INTO handoffs(room_id, message_id, from_member_id, to_role_id, brief) VALUES
                   (1, 1, 3, 50, 'write the digest'),
                   (1, 2, 1, (SELECT id FROM roles WHERE name = 'Coder'), 'complete step 1');
                 INSERT INTO digests(room_id, kind, body) VALUES (1, 'digest', 'old digest');
                 INSERT INTO room_notes(room_id, kind, text, member_id) VALUES (1, 'decision', 'old note', 3);
                 INSERT INTO project_memory(project_id, kind, text, status) VALUES (1, 'fact', 'old memory', 'active');",
            )
            .unwrap();
        conn.execute(
            "UPDATE roles SET instructions = ?1 WHERE name = 'Architect'",
            [OLD_ARCHITECT],
        )
        .unwrap();
        conn.execute(
                "INSERT INTO roles(name, icon, template_id, instructions) VALUES ('Researcher', 'search', 'researcher', ?1)",
                [old_researcher],
            )
            .unwrap();
        conn.pragma_update(None, "user_version", 13).unwrap();
    }
    let conn = open(&path).unwrap();
    let v: i64 = conn
        .pragma_query_value(None, "user_version", |r| r.get(0))
        .unwrap();
    assert_eq!(v, SCHEMA_VERSION);
    let count = |sql: &str| -> i64 { conn.query_row(sql, [], |r| r.get(0)).unwrap() };
    assert_eq!(
        count("SELECT count(*) FROM roles WHERE template_id = 'secretary'"),
        0
    );
    assert_eq!(
        count(
            "SELECT count(*) FROM members WHERE id = 1 AND status = 'removed' AND role_id IS NULL"
        ),
        1
    );
    // A real agent with the secretary role stays in the room as an observer.
    assert_eq!(
        count(
            "SELECT count(*) FROM members WHERE id = 2 AND status = 'waiting' AND role_id IS NULL AND observer = 1"
        ),
        1
    );
    assert_eq!(
        count("SELECT count(*) FROM rooms WHERE secretary_member_id IS NOT NULL"),
        0
    );
    assert_eq!(count("SELECT count(*) FROM inbox WHERE member_id = 1"), 0);
    assert_eq!(count("SELECT count(*) FROM inbox WHERE member_id = 3"), 1);
    // Remove handoff proposals for the secretary role and preserve other proposals and messages.
    assert_eq!(count("SELECT count(*) FROM handoffs"), 1);
    assert_eq!(count("SELECT count(*) FROM messages"), 2);
    assert_eq!(count("SELECT count(*) FROM pragma_foreign_key_check"), 0);
    // Preserve user data from the removed feature.
    for t in ["digests", "room_notes", "project_memory"] {
        assert_eq!(count(&format!("SELECT count(*) FROM {t}")), 1, "{t}");
    }
    assert_eq!(
        count("SELECT count(*) FROM roles WHERE instructions LIKE '%hub_note%'"),
        0
    );
}

#[test]
fn keeps_role_instructions_the_user_edited() {
    let conn = open_in_memory().unwrap();
    conn.execute(
        "UPDATE roles SET instructions = 'use hub_note here' WHERE name = 'Architect'",
        [],
    )
    .unwrap();
    seed_roles(&conn).unwrap();
    let kept: String = conn
        .query_row(
            "SELECT instructions FROM roles WHERE name = 'Architect'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(kept, "use hub_note here");
}

#[test]
fn upgrade_adds_master_role_and_refreshes_unedited_instructions() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("v14.db");
    {
        let conn = open(&path).unwrap();
        conn.execute("DELETE FROM roles WHERE template_id = 'master'", [])
            .unwrap();
        for (template, text) in OLD_INSTRUCTIONS {
            if *template == "coder" || *template == "reviewer" {
                conn.execute(
                    "UPDATE roles SET instructions = ?2 WHERE template_id = ?1",
                    [template, text],
                )
                .unwrap();
            }
        }
        conn.pragma_update(None, "user_version", 14).unwrap();
    }
    let conn = open(&path).unwrap();
    let text = |template: &str| -> String {
        conn.query_row(
            "SELECT instructions FROM roles WHERE template_id = ?1",
            [template],
            |r| r.get(0),
        )
        .unwrap()
    };
    assert!(text("master").starts_with("You are the Master"));
    for template in ["coder", "reviewer"] {
        let want = ROLES.iter().find(|r| r.template == template).unwrap();
        assert_eq!(text(template), want.instructions);
    }
}

#[test]
fn custom_role_named_master_becomes_the_master_role() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("v14.db");
    {
        let conn = open(&path).unwrap();
        conn.execute_batch(
                "DELETE FROM roles WHERE template_id = 'master';
                 INSERT INTO roles(name, icon, instructions, edited) VALUES ('master', 'user', 'mine', 1);",
            )
            .unwrap();
        conn.pragma_update(None, "user_version", 14).unwrap();
    }
    let conn = open(&path).unwrap();
    let rows: Vec<(String, Option<String>, String)> = conn
        .prepare("SELECT name, template_id, instructions FROM roles WHERE lower(name) = 'master'")
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(
        rows,
        [(
            "master".to_string(),
            Some("master".to_string()),
            "mine".to_string()
        )]
    );
}

#[test]
fn migrates_v10_database_adds_role_scope() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("v10.db");
    {
        let conn = open(&path).unwrap();
        conn.execute_batch(
            "ALTER TABLE permission_rules DROP COLUMN role_id;
                 INSERT INTO projects(id, name, folder) VALUES (1, 'p', 'C:/p');
                 INSERT INTO permission_rules(project_id, provider, rule, scope)
                   VALUES (1, 'claude_code', 'Bash(cargo test:*)', 'always');",
        )
        .unwrap();
        conn.pragma_update(None, "user_version", 10).unwrap();
    }
    let conn = open(&path).unwrap();
    let v: i64 = conn
        .pragma_query_value(None, "user_version", |r| r.get(0))
        .unwrap();
    assert_eq!(v, SCHEMA_VERSION);
    // Existing rules remain project-wide.
    let role: Option<i64> = conn
        .query_row("SELECT role_id FROM permission_rules", [], |r| r.get(0))
        .unwrap();
    assert_eq!(role, None);
    // Deleting the role deletes its rules instead of promoting them to project-wide rules.
    conn.execute_batch(
        "INSERT INTO roles(id, name, icon, instructions) VALUES (99, 'Temporary', 'x', '');
             INSERT INTO permission_rules(project_id, provider, rule, scope, role_id)
               VALUES (1, 'claude_code', 'Bash(npm test:*)', 'always', 99);
             DELETE FROM roles WHERE id = 99;",
    )
    .unwrap();
    let n: i64 = conn
        .query_row("SELECT count(*) FROM permission_rules", [], |r| r.get(0))
        .unwrap();
    assert_eq!(n, 1);
}

#[test]
fn migrates_v9_database_revokes_risky_prefix_rules() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("v9.db");
    {
        let conn = open(&path).unwrap();
        conn.pragma_update(None, "user_version", 9).unwrap();
        conn.execute_batch(
                "INSERT INTO projects(id, name, folder) VALUES (1, 'p', 'C:/p'), (2, 'q', 'C:/q');
                 INSERT INTO rooms(id, code, project_id, name) VALUES (1, 'aaa', 1, 'Open'), (2, 'bbb', 2, 'Closed');
                 INSERT INTO permission_rules(project_id, provider, rule, scope) VALUES
                   (1, 'claude_code', 'Bash(git push:*)', 'always'),
                   (1, 'claude_code', 'Bash(git status:*)', 'always'),
                   (1, 'claude_code', 'Bash(git push origin main)', 'always'),
                   (1, 'claude_code', 'PowerShell(Remove-Item:*)', 'always'),
                   (1, 'claude_code', 'Bash(git:*)', 'once'),
                   (1, 'antigravity', 'command(git)', 'always'),
                   (2, 'claude_code', 'Bash(rm:*)', 'always');",
            )
            .unwrap();
        conn.execute("UPDATE rooms SET status='closed' WHERE id=2", [])
            .unwrap();
    }
    let conn = open(&path).unwrap();
    let v: i64 = conn
        .pragma_query_value(None, "user_version", |r| r.get(0))
        .unwrap();
    assert_eq!(v, SCHEMA_VERSION);
    let rules: Vec<String> = conn
        .prepare("SELECT rule FROM permission_rules ORDER BY id")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(
        rules,
        [
            "Bash(git status:*)",
            "Bash(git push origin main)",
            "Bash(git:*)",
            "command(git)"
        ]
    );
    let events = |room: i64| -> Vec<String> {
        conn.prepare("SELECT body FROM messages WHERE room_id = ?1 AND kind = 'event'")
            .unwrap()
            .query_map([room], |r| r.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    };
    let e1 = events(1);
    assert_eq!(e1.len(), 1, "{e1:?}");
    assert!(e1[0].contains("Bash(git push:*)") && e1[0].contains("PowerShell(Remove-Item:*)"));
    assert!(!e1[0].contains("git status"));
    // If the project has no open room, notify its most recent room.
    let e2 = events(2);
    assert_eq!(e2.len(), 1, "{e2:?}");
    assert!(e2[0].contains("Bash(rm:*)"));
}

#[test]
fn migrates_v18_without_resetting_session_size() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("v18.db");
    {
        let conn = open(&path).unwrap();
        conn.execute_batch(
                "ALTER TABLE members DROP COLUMN session_context_window;
                 PRAGMA user_version = 18;
                 INSERT INTO rooms(id, code, name) VALUES (1, 'aaa', 'Old room');
                 INSERT INTO members(id, room_id, app, label, session_key, status, cli_session_id, session_tokens)
                   VALUES (1, 1, 'claude_code', 'Claude', 'sk_1', 'waiting', 'old-session', 178000);",
            )
            .unwrap();
    }
    let conn = open(&path).unwrap();
    let session: (String, i64, Option<i64>) = conn
            .query_row(
                "SELECT cli_session_id, session_tokens, session_context_window FROM members WHERE id = 1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap();
    assert_eq!(session, ("old-session".into(), 178_000, None));
}

#[test]
fn migrates_v16_database_drops_window_members() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("v16.db");
    {
        let conn = open(&path).unwrap();
        conn.execute_batch(
                "INSERT INTO rooms(id, code, name, flow) VALUES (1, 'aaa', 'Old room', 'labels');
                 INSERT INTO members(id, room_id, app, label, session_key, status, wake_mode, launched_by_hub)
                   VALUES (1, 1, 'claude_code', 'Claude', 'sk_1', 'waiting', 'listen', 0),
                          (2, 1, 'codex', 'Codex', 'sk_2', 'waiting', 'resume', 1),
                          (3, 1, 'antigravity', 'Antigravity', 'sk_3', 'waiting', 'resume', 1);
                 UPDATE rooms SET writer_member_id = 1, master_member_id = 1 WHERE id = 1;
                 UPDATE members SET summary_seen_version = 3 WHERE id IN (2, 3);
                 INSERT INTO plans(id, room_id) VALUES (1, 1);
                 INSERT INTO tasks(id, plan_id, member_id, label_id, title, status)
                   VALUES (1, 1, 1, 1, 'window task', 'todo'),
                          (2, 1, 2, 1, 'dependent task', 'todo');
                 INSERT INTO task_deps(task_id, depends_on) VALUES (2, 1);
                 INSERT INTO rooms(id, code, name, flow) VALUES (2, 'bbb', 'Role room', 'roles');
                 INSERT INTO members(id, room_id, app, label, session_key, status, wake_mode, launched_by_hub)
                   VALUES (4, 2, 'claude_code', 'Window', 'sk_4', 'waiting', 'listen', 0);
                 UPDATE rooms SET writer_member_id = 4 WHERE id = 2;
                 INSERT INTO messages(id, room_id, member_id, body) VALUES (1, 1, 1, 'hello');
                 INSERT INTO inbox(member_id, message_id, wake) VALUES (1, 1, 1);
                 INSERT INTO settings(key, value) VALUES ('replace:rk_abc', '1'), ('khac', 'giu');",
            )
            .unwrap();
        conn.pragma_update(None, "user_version", 16).unwrap();
    }
    let conn = open(&path).unwrap();
    let v: i64 = conn
        .pragma_query_value(None, "user_version", |r| r.get(0))
        .unwrap();
    assert_eq!(v, SCHEMA_VERSION);
    let status = |id: i64| -> String {
        conn.query_row("SELECT status FROM members WHERE id = ?1", [id], |r| {
            r.get(0)
        })
        .unwrap()
    };
    assert_eq!(status(1), "removed");
    assert_eq!(status(2), "waiting");
    let (writer, master): (Option<i64>, Option<i64>) = conn
        .query_row(
            "SELECT writer_member_id, master_member_id FROM rooms WHERE id = 1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(writer, None);
    assert_eq!(master, Some(2));
    let pending: i64 = conn
        .query_row("SELECT count(*) FROM inbox WHERE member_id = 1", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(pending, 0);
    let settings: Vec<String> = conn
        .prepare("SELECT key FROM settings WHERE key LIKE 'replace:%' OR key = 'khac'")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(settings, ["khac"]);

    let seen: i64 = conn
        .query_row(
            "SELECT summary_seen_version FROM members WHERE id = 2",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(seen, -1);
    let task_status = |id: i64| -> String {
        conn.query_row("SELECT status FROM tasks WHERE id = ?1", [id], |r| r.get(0))
            .unwrap()
    };
    assert_eq!(task_status(1), "cancelled");
    assert_eq!(task_status(2), "cancelled");
    let reported: Option<i64> = conn
        .query_row("SELECT reported_at FROM plans WHERE id = 1", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert!(reported.is_some());
    let events = |room: i64| -> Vec<String> {
        conn.prepare("SELECT body FROM messages WHERE room_id = ?1 AND kind = 'event'")
            .unwrap()
            .query_map([room], |r| r.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    };
    let e1 = events(1);
    assert!(
        e1.iter().any(|e| e == "Claude has left the room."),
        "{e1:?}"
    );
    assert!(
        e1.iter().any(|e| e == "Codex automatically became Master."),
        "{e1:?}"
    );
    // In a role-based room, clear the writer if it was a terminal-window member and post a notice.
    let writer2: Option<i64> = conn
        .query_row("SELECT writer_member_id FROM rooms WHERE id = 2", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(writer2, None);
    let e2 = events(2);
    assert!(
        e2.iter().any(|e| e == "Window has left the room."),
        "{e2:?}"
    );
    assert!(
        e2.iter().any(|e| e.contains("The designated writer")),
        "{e2:?}"
    );
}

fn v34_schema() -> String {
    let start = SCHEMA.find("CREATE INDEX idx_turn_usage_room").unwrap();
    let before = &SCHEMA[..start];
    format!("{before}PRAGMA user_version = 34;")
}

#[test]
fn migrates_v34_keeping_turn_usage_and_adding_empty_model_usage() {
    let conn = Connection::open_in_memory().unwrap();
    conn.execute_batch(&v34_schema()).unwrap();
    assert!(!has_column(&conn, "turn_model_usage", "turn_id").unwrap());
    conn.execute_batch(
        "INSERT INTO rooms(id, code, name, flow) VALUES (1, 'old', 'Old room', 'labels');
         INSERT INTO members(id, room_id, app, label, session_key)
             VALUES (1, 1, 'claude_code', 'Coder', 'old');
         INSERT INTO turn_usage(id, member_id, room_id, provider, status, source, input_tokens)
             VALUES (7, 1, 1, 'claude_code', 'ok', 'result.usage', 42);",
    )
    .unwrap();

    let conn = prepare(conn).unwrap();

    assert_schema_is_current(&conn);
    let kept: (i64, i64) = conn
        .query_row("SELECT id, input_tokens FROM turn_usage", [], |row| {
            Ok((row.get(0)?, row.get(1)?))
        })
        .unwrap();
    assert_eq!(kept, (7, 42));
    let model_rows: i64 = conn
        .query_row("SELECT count(*) FROM turn_model_usage", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(model_rows, 0);
    let room_index: i64 = conn
        .query_row(
            "SELECT count(*) FROM sqlite_master WHERE name = 'idx_turn_usage_room'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(room_index, 1);
}

fn v5_baseline_schema() -> String {
    let stripped_columns: String = SCHEMA
        .replace("\r\n", "\n")
        .split_inclusive('\n')
        .filter(|line| {
            ![
                "  permission_mode ",
                "  plan_follow_up_required ",
                "  flow ",
                "  master_member_id ",
                "  session_context_window ",
                "  git_branch ",
                "  effort ",
                "  wake_error ",
                "  wake_error_at ",
                "  idle_since ",
                "  slept_at ",
                "  task_id ",
            ]
            .iter()
            .any(|prefix| line.starts_with(prefix))
        })
        .collect();
    let labels_start = stripped_columns.find("CREATE TABLE labels (").unwrap();
    let notes_start = stripped_columns.find("CREATE TABLE room_notes (").unwrap();
    let without_labels = format!(
        "{}{}",
        &stripped_columns[..labels_start],
        &stripped_columns[notes_start..]
    );
    let digest_start = without_labels.find("CREATE TABLE room_digests (").unwrap();
    let settings_start = without_labels.find("CREATE TABLE settings (").unwrap();
    format!(
        "{}{}",
        &without_labels[..digest_start],
        &without_labels[settings_start..]
    )
}

fn assert_schema_is_current(conn: &Connection) {
    let version: i64 = conn
        .pragma_query_value(None, "user_version", |r| r.get(0))
        .unwrap();
    assert_eq!(version, SCHEMA_VERSION);
    let fk_errors: i64 = conn
        .query_row("SELECT count(*) FROM pragma_foreign_key_check", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(fk_errors, 0);
    for table in [
        "attachments",
        "room_digests",
        "member_handoffs",
        "turn_model_usage",
        "room_git",
        "room_prs",
        "permission_requests",
        "permission_rules",
        "labels",
        "member_labels",
        "plans",
        "tasks",
        "task_deps",
        "task_stage_history",
        "task_quota_failures",
        "plan_harness",
        "plan_gate_versions",
        "harness_completions",
        "task_gate_state",
        "software_task_checks",
        "software_reviews",
        "skills",
        "skill_revisions",
        "message_skills",
    ] {
        conn.query_row(&format!("SELECT count(*) FROM {table}"), [], |r| {
            r.get::<_, i64>(0)
        })
        .unwrap_or_else(|e| panic!("expected table {table} to exist: {e}"));
    }
    for (table, column) in [
        ("members", "git_branch"),
        ("members", "effort"),
        ("members", "wake_error"),
        ("members", "wake_error_at"),
        ("members", "idle_since"),
        ("members", "slept_at"),
        ("members", "session_context_window"),
        ("rooms", "flow"),
        ("rooms", "master_member_id"),
        ("rooms", "permission_mode"),
        ("rooms", "plan_follow_up_required"),
        ("messages", "task_id"),
        ("room_digests", "decisions"),
        ("room_digests", "through_msg_id"),
        ("room_digests", "updated_by"),
        ("room_digests", "updated_at"),
        ("member_handoffs", "id"),
        ("member_handoffs", "member_id"),
        ("member_handoffs", "text"),
        ("member_handoffs", "through_msg_id"),
        ("member_handoffs", "created_at"),
        ("turn_model_usage", "turn_id"),
        ("turn_model_usage", "model"),
        ("turn_model_usage", "cost_usd"),
        ("tasks", "result_msg_id"),
        ("tasks", "step_id"),
        ("permission_rules", "role_id"),
        ("permission_requests", "delivery"),
        ("permission_requests", "task_id"),
        ("skills", "enabled"),
        ("skill_revisions", "description"),
        ("message_skills", "skill_revision_id"),
    ] {
        assert!(
            has_column(conn, table, column).unwrap(),
            "expected column {table}.{column}"
        );
    }
    let roles: i64 = conn
        .query_row("SELECT count(*) FROM roles", [], |r| r.get(0))
        .unwrap();
    assert_eq!(roles, ROLES.len() as i64);
    let labels: i64 = conn
        .query_row("SELECT count(*) FROM labels WHERE builtin = 1", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(labels, LABELS.len() as i64);
}

#[test]
fn migration_table_is_contiguous_and_uses_no_manual_transactions() {
    let versions: Vec<i64> = MIGRATIONS.iter().map(|m| m.version).collect();
    let expected: Vec<i64> = ((MIN_MIGRATABLE_VERSION + 1)..=SCHEMA_VERSION).collect();
    assert_eq!(versions, expected);
    for migration in MIGRATIONS {
        let upper = migration.sql.to_ascii_uppercase();
        assert!(
            !upper.contains("BEGIN;") && !upper.contains("COMMIT;"),
            "migration v{} must rely on the unified runner transaction",
            migration.version
        );
    }
}

#[test]
fn fresh_database_and_every_prior_schema_version_upgrade_to_current() {
    let fresh = open_in_memory().unwrap();
    assert_schema_is_current(&fresh);

    let v5_sql = v5_baseline_schema();
    for start_version in MIN_MIGRATABLE_VERSION..SCHEMA_VERSION {
        let conn = Connection::open_in_memory().unwrap();
        conn.pragma_update(None, "foreign_keys", "ON").unwrap();
        conn.execute_batch(&v5_sql).unwrap();
        conn.pragma_update(None, "user_version", MIN_MIGRATABLE_VERSION)
            .unwrap();
        run_migrations(&conn, MIN_MIGRATABLE_VERSION, start_version).unwrap();
        let current: i64 = conn
            .pragma_query_value(None, "user_version", |r| r.get(0))
            .unwrap();
        assert_eq!(current, start_version);

        let upgraded =
            prepare(conn).unwrap_or_else(|e| panic!("upgrade from v{start_version} failed: {e:#}"));
        assert_schema_is_current(&upgraded);
    }
}

#[test]
fn rejects_unsupported_schema_versions() {
    for bad_version in [MIN_MIGRATABLE_VERSION - 1, SCHEMA_VERSION + 1] {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(SCHEMA).unwrap();
        conn.pragma_update(None, "user_version", bad_version)
            .unwrap();
        let error = prepare(conn).unwrap_err().to_string();
        assert!(
            error.contains(&format!("schema version {bad_version}"))
                && error.contains(&format!("requires {SCHEMA_VERSION}")),
            "unexpected error for v{bad_version}: {error}"
        );
    }
}

#[test]
fn failed_migration_rolls_back_its_transaction_and_preserves_user_version() {
    let conn = Connection::open_in_memory().unwrap();
    conn.execute_batch("CREATE TABLE items(id INTEGER PRIMARY KEY);")
        .unwrap();
    conn.pragma_update(None, "user_version", 99).unwrap();

    let broken = Migration {
        version: 100,
        sql: "INSERT INTO items(id) VALUES (1); INVALID SQL STATEMENT;",
        skip_if_column: None,
        after: None,
    };
    let err = apply_migration(&conn, &broken).unwrap_err();
    assert!(err.to_string().contains("v100"), "{err}");

    let count: i64 = conn
        .query_row("SELECT count(*) FROM items", [], |r| r.get(0))
        .unwrap();
    assert_eq!(count, 0, "partial writes must roll back");
    let version: i64 = conn
        .pragma_query_value(None, "user_version", |r| r.get(0))
        .unwrap();
    assert_eq!(version, 99, "user_version must remain unchanged on failure");
}

#[test]
fn failed_v17_hook_rolls_back_sql_first_room_and_user_version() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("v16_hook_fail.db");
    {
        let conn = open(&path).unwrap();
        conn.execute_batch(
                "INSERT INTO rooms(id, code, name, flow) VALUES
                     (1, 'r1', 'Room 1', 'roles'),
                     (2, 'r2', 'Room 2', 'roles');
                 INSERT INTO members(id, room_id, app, label, session_key, status, wake_mode, launched_by_hub) VALUES
                     (1, 1, 'claude_code', 'Window 1', 'sk_1', 'waiting', 'listen', 0),
                     (2, 2, 'claude_code', 'Window 2', 'sk_2', 'waiting', 'listen', 0);
                 INSERT INTO settings(key, value) VALUES ('replace:demo', '1');
                 CREATE TRIGGER fail_second_room_member
                     BEFORE UPDATE ON members
                     WHEN NEW.id = 2
                 BEGIN
                     SELECT RAISE(ABORT, 'injected v17 hook failure');
                 END;
                 PRAGMA user_version = 16;",
            )
            .unwrap();
    }

    let err = open(&path).unwrap_err();
    assert!(
        format!("{err:#}").contains("injected v17 hook failure"),
        "expected injected hook failure, got: {err:#}"
    );

    let conn = Connection::open(&path).unwrap();
    let version: i64 = conn
        .pragma_query_value(None, "user_version", |r| r.get(0))
        .unwrap();
    assert_eq!(version, 16, "user_version must remain 16 on rollback");

    let setting_count: i64 = conn
        .query_row(
            "SELECT count(*) FROM settings WHERE key = 'replace:demo'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(
        setting_count, 1,
        "SQL deletion from 017_drop_window_members.sql must roll back"
    );

    let statuses: Vec<(i64, String)> = conn
        .prepare("SELECT id, status FROM members ORDER BY id")
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    assert_eq!(
        statuses,
        [(1, "waiting".to_string()), (2, "waiting".to_string())],
        "first room updates in v17 hook must roll back with second room failure"
    );

    let event_count: i64 = conn
        .query_row(
            "SELECT count(*) FROM messages WHERE kind = 'event'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(event_count, 0, "hook event messages must roll back");
}

#[test]
fn upgrades_v37_leaving_existing_skills_made_by_the_user() {
    let conn = open_in_memory().unwrap();
    conn.execute_batch("ALTER TABLE skills DROP COLUMN proposed_by;")
        .unwrap();
    conn.pragma_update(None, "user_version", 37).unwrap();
    conn.execute_batch("INSERT INTO skills(id) VALUES (1), (2);")
        .unwrap();
    assert!(!has_column(&conn, "skills", "proposed_by").unwrap());

    run_migrations(&conn, 37, SCHEMA_VERSION).unwrap();

    assert_eq!(user_version(&conn), SCHEMA_VERSION);
    let proposed: Vec<Option<String>> = conn
        .prepare("SELECT proposed_by FROM skills ORDER BY id")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(proposed, [None, None]);
}

#[test]
fn upgrades_v38_to_the_same_document_tables_as_a_fresh_database() {
    let tables = |conn: &Connection| -> Vec<(String, String)> {
        conn.prepare(
            "SELECT name, sql FROM sqlite_schema WHERE name IN
               ('skill_blobs', 'skill_revision_files', 'message_skill_documents') ORDER BY name",
        )
        .unwrap()
        // A Windows checkout can give the two SQL files different line endings, and a column
        // that a later migration added is not laid out like one in `schema.sql`.
        .query_map([], |r| {
            let sql: String = r.get(1)?;
            Ok((
                r.get(0)?,
                sql.split_whitespace().collect::<Vec<_>>().join(" "),
            ))
        })
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
    };
    let conn = open_in_memory().unwrap();
    let fresh = tables(&conn);
    assert_eq!(fresh.len(), 3);
    conn.execute_batch(
        "DROP TABLE message_skill_documents;
         DROP TABLE skill_revision_files;
         DROP TABLE skill_blobs;
         INSERT INTO skills(id, enabled, proposed_by) VALUES (1, 1, 'Claude');
         INSERT INTO skill_revisions(id, skill_id, revision, name, description, instructions)
           VALUES (1, 1, 1, 'Review', 'When reviewing.', 'Be strict.');
         UPDATE skills SET current_revision_id = 1;",
    )
    .unwrap();
    conn.pragma_update(None, "user_version", 38).unwrap();

    run_migrations(&conn, 38, SCHEMA_VERSION).unwrap();

    assert_eq!(user_version(&conn), SCHEMA_VERSION);
    assert_eq!(tables(&conn), fresh);
    let hub = crate::hub::Hub::new(conn, "http://127.0.0.1:7777");
    let skill = hub.skill(1).unwrap();
    assert!(skill.summary.enabled && skill.documents.is_empty());
    assert_eq!(skill.summary.document_count, 0);
    assert_eq!(skill.instructions, "Be strict.");
}

#[test]
fn upgrades_v39_keeping_documents_as_documents() {
    let conn = open_in_memory().unwrap();
    conn.execute_batch(
        "DROP TABLE message_skill_documents;
         DROP TABLE skill_revision_files;
         CREATE TABLE skill_revision_files (
           id          INTEGER PRIMARY KEY,
           revision_id INTEGER NOT NULL REFERENCES skill_revisions(id),
           name        TEXT NOT NULL,
           media_type  TEXT NOT NULL,
           size_bytes  INTEGER NOT NULL,
           sha256      TEXT NOT NULL REFERENCES skill_blobs(sha256),
           UNIQUE (revision_id, name COLLATE NOCASE)
         );
         CREATE TABLE message_skill_documents (
           message_id             INTEGER NOT NULL REFERENCES messages(id) ON DELETE CASCADE,
           skill_revision_file_id INTEGER NOT NULL REFERENCES skill_revision_files(id),
           PRIMARY KEY (message_id, skill_revision_file_id)
         );
         INSERT INTO skills(id) VALUES (1);
         INSERT INTO skill_revisions(id, skill_id, revision, name, instructions)
           VALUES (1, 1, 1, 'Review', 'Be strict.');
         UPDATE skills SET current_revision_id = 1;
         INSERT INTO skill_blobs(sha256, content, size_bytes) VALUES ('abc', 'Guide', 5);
         INSERT INTO skill_revision_files(revision_id, name, media_type, size_bytes, sha256)
           VALUES (1, 'guide.md', 'text/markdown', 5, 'abc');",
    )
    .unwrap();
    conn.pragma_update(None, "user_version", 39).unwrap();
    assert!(!has_column(&conn, "skill_revision_files", "kind").unwrap());

    run_migrations(&conn, 39, SCHEMA_VERSION).unwrap();

    assert_eq!(user_version(&conn), SCHEMA_VERSION);
    let row: (String, Option<String>) = conn
        .query_row(
            "SELECT kind, interpreter FROM skill_revision_files WHERE name = 'guide.md'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(row, ("document".to_string(), None));
    let hub = crate::hub::Hub::new(conn, "http://127.0.0.1:7777");
    let skill = hub.skill(1).unwrap();
    assert_eq!(skill.documents.len(), 1);
    assert!(skill.scripts.is_empty());
    assert_eq!(
        (skill.summary.document_count, skill.summary.script_count),
        (1, 0)
    );
}
