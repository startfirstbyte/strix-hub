use super::*;
use crate::agents::Provider;
use crate::hub::Hub;
use std::path::PathBuf;

fn hub_and_job(provider: Provider, session: Option<&str>) -> (Hub, AgentJob) {
    let hub = Hub::new(crate::db::open_in_memory().unwrap(), "http://localhost");
    let code = hub.create_room("", "Work", None, "review").unwrap().code;
    let (room, key) = hub.add_test_member(&code, "claude_code", None).unwrap();
    let member_id = hub.member(&key).unwrap().id;
    let job = AgentJob {
        member_id,
        room_id: room,
        room_code: code,
        flow: "roles".into(),
        key,
        label: "Member".into(),
        role: "Coder".into(),
        labels: Vec::new(),
        is_master: false,
        provider,
        model: None,
        effort: None,
        session: session.map(String::from),
        folder: PathBuf::new(),
        mode: "review".into(),
        permission_mode: None,
        turn_access: None,
        can_write: true,
        turn_rules: Vec::new(),
        handoff_due: false,
        claude_rules: Vec::new(),
    };
    (hub, job)
}

/// Run the whole life of one CLI run: start the row, then finish it.
fn record(hub: &Hub, job: &AgentJob, end: TurnEnd, stdout: &[u8]) {
    TurnUsageRow::begin(hub, job).finish(end, stdout);
}

type Row = (
    String,
    String,
    Option<i64>,
    Option<i64>,
    Option<i64>,
    Option<i64>,
);

fn rows(hub: &Hub) -> Vec<Row> {
    let conn = hub.conn();
    let mut stmt = conn
        .prepare(
            "SELECT status, source, input_tokens, output_tokens, cache_read_tokens, cache_write_tokens
             FROM turn_usage ORDER BY id",
        )
        .unwrap();
    stmt.query_map([], |r| {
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
    .map(Result::unwrap)
    .collect()
}

fn agy_out(conversation: &str, input: i64, output: i64) -> Vec<u8> {
    format!(
        r#"{{"event":"result","result":{{"conversation_id":"{conversation}","status":"success","usage":{{"input":{input},"output":{output}}}}}}}"#
    )
    .into_bytes()
}

#[test]
fn cache_hit_ratio_uses_the_provider_input_breakdown() {
    let counters = Counters {
        input: Some(100),
        cache_read: Some(80),
        cache_write: Some(20),
        ..Counters::default()
    };
    // Claude uses result.usage for both first and subsequent turns.
    let fresh = Counters {
        cache_read: Some(0),
        ..counters
    };
    assert_eq!(
        cache_hit_ratio(Provider::Claude, "ok", "result.usage", fresh),
        Some(0.0)
    );
    for (provider, source, expected) in [
        (Provider::Claude, "result.usage", 0.4),
        (Provider::Codex, "result.usage.delta", 0.8),
        (Provider::Antigravity, "result.usage.first", 0.4),
    ] {
        assert_eq!(
            cache_hit_ratio(provider, "ok", source, counters),
            Some(expected)
        );
    }
    let without_write = Counters {
        cache_read: Some(40),
        cache_write: None,
        ..counters
    };
    assert_eq!(
        cache_hit_ratio(Provider::Codex, "ok", "result.usage.delta", without_write),
        Some(0.4)
    );
    assert_eq!(
        cache_hit_ratio(Provider::Claude, "ok", "result.usage", without_write),
        None
    );
}

#[test]
fn cache_hit_ratio_excludes_unusable_turns_and_counters() {
    let counters = Counters {
        input: Some(100),
        cache_read: Some(80),
        cache_write: Some(20),
        ..Counters::default()
    };
    for (status, source) in [
        ("ok", "result.usage.no_baseline"),
        ("ok", "result.usage.reset"),
        ("ok", "none"),
        ("error", "result.usage.delta"),
    ] {
        assert_eq!(
            cache_hit_ratio(Provider::Codex, status, source, counters),
            None
        );
    }
    for missing in [
        Counters {
            input: None,
            ..counters
        },
        Counters {
            cache_read: None,
            ..counters
        },
        Counters {
            cache_write: None,
            ..counters
        },
    ] {
        assert_eq!(
            cache_hit_ratio(Provider::Antigravity, "ok", "result.usage.delta", missing),
            None
        );
    }
    for invalid in [
        Counters {
            input: Some(0),
            cache_read: Some(0),
            ..counters
        },
        Counters {
            cache_read: Some(101),
            ..counters
        },
        Counters {
            cache_write: Some(-1),
            ..counters
        },
    ] {
        assert_eq!(
            cache_hit_ratio(Provider::Codex, "ok", "result.usage.delta", invalid),
            None
        );
    }
}

#[test]
fn claude_turn_records_cache_counters_from_the_result_event() {
    let (hub, job) = hub_and_job(Provider::Claude, None);
    let out = br#"{"type":"result","is_error":false,"result":"ok","usage":{"input_tokens":10,"cache_read_input_tokens":500,"cache_creation_input_tokens":20,"output_tokens":5}}"#;
    record(&hub, &job, TurnEnd::Ok, out);
    assert_eq!(
        rows(&hub),
        vec![(
            "ok".into(),
            "result.usage".into(),
            Some(10),
            Some(5),
            Some(500),
            Some(20)
        )]
    );
}

#[test]
fn agy_turn_records_the_difference_from_the_previous_counter() {
    let (hub, job) = hub_and_job(Provider::Antigravity, None);
    record(&hub, &job, TurnEnd::Ok, &agy_out("c1", 18_463, 95));
    let resumed = AgentJob {
        session: Some("c1".into()),
        ..job
    };
    record(&hub, &resumed, TurnEnd::Ok, &agy_out("c1", 20_832, 164));
    let rows = rows(&hub);
    assert_eq!(rows[0].1, "result.usage.first");
    assert_eq!(rows[0].2, Some(18_463));
    assert_eq!(rows[1].1, "result.usage.delta");
    assert_eq!((rows[1].2, rows[1].3), (Some(2_369), Some(69)));
}

#[test]
fn agy_counter_without_a_baseline_or_after_a_reset_stays_null() {
    let (hub, job) = hub_and_job(Provider::Antigravity, Some("c9"));
    record(&hub, &job, TurnEnd::Ok, &agy_out("c9", 5_000, 50));
    record(&hub, &job, TurnEnd::Ok, &agy_out("c9", 900, 10));
    let rows = rows(&hub);
    assert_eq!(
        (rows[0].1.as_str(), rows[0].2),
        ("result.usage.no_baseline", None)
    );
    assert_eq!(
        (rows[1].1.as_str(), rows[1].2),
        ("result.usage.reset", None)
    );
}

#[test]
fn a_new_conversation_does_not_inherit_the_old_baseline() {
    let (hub, job) = hub_and_job(Provider::Antigravity, None);
    record(&hub, &job, TurnEnd::Ok, &agy_out("old", 50_000, 500));
    record(&hub, &job, TurnEnd::Ok, &agy_out("new", 1_000, 10));
    assert_eq!(rows(&hub)[1].2, Some(1_000));
}

#[test]
fn stopped_and_timed_out_turns_keep_their_status_without_figures() {
    let (hub, job) = hub_and_job(Provider::Claude, None);
    record(&hub, &job, TurnEnd::Stopped, &[]);
    record(&hub, &job, TurnEnd::TimedOut, &[]);
    let rows = rows(&hub);
    assert_eq!((rows[0].0.as_str(), rows[0].2), ("stopped", None));
    assert_eq!((rows[1].0.as_str(), rows[1].2), ("timed_out", None));
}

#[test]
fn agy_turn_after_one_without_usage_has_no_baseline_and_rebuilds_it() {
    let (hub, job) = hub_and_job(Provider::Antigravity, None);
    record(&hub, &job, TurnEnd::Ok, &agy_out("c1", 18_463, 95));
    let resumed = AgentJob {
        session: Some("c1".into()),
        ..job
    };
    let no_usage = br#"{"event":"result","result":{"conversation_id":"c1","status":"success"}}"#;
    record(&hub, &resumed, TurnEnd::Ok, no_usage);
    record(&hub, &resumed, TurnEnd::Ok, &agy_out("c1", 23_500, 300));
    record(&hub, &resumed, TurnEnd::Ok, &agy_out("c1", 24_000, 320));
    let rows = rows(&hub);
    assert_eq!(rows[2].1, "result.usage.no_baseline");
    assert_eq!(rows[2].2, None);
    assert_eq!(
        (rows[3].1.as_str(), rows[3].2),
        ("result.usage.delta", Some(500))
    );
}

#[test]
fn a_run_dropped_before_finishing_is_marked_interrupted() {
    let (hub, job) = hub_and_job(Provider::Claude, None);
    drop(TurnUsageRow::begin(&hub, &job));
    let _running = TurnUsageRow::begin(&hub, &job);
    mark_interrupted(&hub.conn()).unwrap();
    let statuses: Vec<String> = rows(&hub).into_iter().map(|r| r.0).collect();
    assert_eq!(statuses, ["interrupted", "interrupted"]);
}
