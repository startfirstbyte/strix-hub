use super::*;
use crate::db;
use serde_json::json;

struct Fixture {
    hub: Hub,
    code: String,
    room: i64,
    member: i64,
}

fn fixture() -> Fixture {
    let hub = Hub::new(db::open_in_memory().unwrap(), "http://127.0.0.1:7777");
    let code = hub.create_room("", "Work", None, "review").unwrap().code;
    let (room, key) = hub.add_test_member(&code, "claude_code", None).unwrap();
    let member = hub.member(&key).unwrap().id;
    Fixture {
        hub,
        code,
        room,
        member,
    }
}

impl Fixture {
    /// One `turn_usage` row with the figures of an Antigravity-style run.
    fn run(
        &self,
        provider: &str,
        status: &str,
        model: Option<&str>,
        tokens: Option<[i64; 3]>,
    ) -> i64 {
        self.run_in(self.room, provider, status, model, tokens)
    }

    fn run_in(
        &self,
        room: i64,
        provider: &str,
        status: &str,
        model: Option<&str>,
        tokens: Option<[i64; 3]>,
    ) -> i64 {
        let [input, output, cache_read] = tokens.map_or([None; 3], |t| t.map(Some));
        let conn = self.hub.conn();
        conn.execute(
            "INSERT INTO turn_usage (member_id, room_id, provider, model, status, source,
                input_tokens, output_tokens, cache_read_tokens)
             VALUES (?1, ?2, ?3, ?4, ?5, 'fixture', ?6, ?7, ?8)",
            params![
                self.member,
                room,
                provider,
                model,
                status,
                input,
                output,
                cache_read
            ],
        )
        .unwrap();
        conn.last_insert_rowid()
    }

    /// One `turn_model_usage` row: input, output, cache read, cache write, cost.
    fn model(&self, turn: i64, model: &str, figures: [i64; 4], cost: Option<f64>) {
        let [input, output, read, write] = figures;
        self.hub
            .conn()
            .execute(
                "INSERT INTO turn_model_usage (turn_id, model, input_tokens, output_tokens,
                    cache_read_tokens, cache_write_tokens, cost_usd)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![turn, model, input, output, read, write, cost],
            )
            .unwrap();
    }

    fn usage(&self) -> serde_json::Value {
        serde_json::to_value(self.hub.room_usage(&self.code).unwrap()).unwrap()
    }
}

#[test]
fn claude_models_add_up_across_turns_in_the_documented_shape() {
    let f = fixture();
    let first = f.run("claude_code", "ok", None, None);
    f.model(first, "claude-opus-5-5", [10, 100, 1000, 50], Some(0.25));
    f.model(first, "claude-haiku-5-5", [2, 5, 20, 3], Some(0.01));
    let second = f.run("claude_code", "error", None, None);
    f.model(second, "claude-opus-5-5", [5, 40, 500, 0], Some(0.125));

    assert_eq!(
        f.usage(),
        json!({
            "models": [
                {"provider": "claude", "model": "claude-opus-5-5", "turns": 2,
                 "input_tokens": 1565, "cached_tokens": 1500, "output_tokens": 140, "cost_usd": 0.375},
                {"provider": "claude", "model": "claude-haiku-5-5", "turns": 1,
                 "input_tokens": 25, "cached_tokens": 20, "output_tokens": 5, "cost_usd": 0.01},
            ],
            "unmeasured": [],
        })
    );
}

#[test]
fn a_model_missing_a_cost_in_any_turn_has_no_cost() {
    let f = fixture();
    let first = f.run("claude_code", "ok", None, None);
    f.model(first, "claude-opus-5-5", [1, 1, 0, 0], Some(0.5));
    let second = f.run("claude_code", "ok", None, None);
    f.model(second, "claude-opus-5-5", [1, 1, 0, 0], None);
    assert!(f.usage()["models"][0]["cost_usd"].is_null());
}

#[test]
fn runs_without_figures_are_counted_per_provider() {
    let f = fixture();
    let measured = f.run("claude_code", "ok", None, None);
    f.model(measured, "claude-opus-5-5", [1, 1, 0, 0], None);
    f.run("claude_code", "ok", None, None);
    f.run("claude_code", "stopped", None, None);
    f.run("codex", "ok", None, None);
    f.run("codex", "error", None, None);
    f.run("antigravity", "ok", Some("gemini"), None);
    f.run("antigravity", "ok", Some("gemini"), Some([10, 2, 4]));

    assert_eq!(
        f.usage()["unmeasured"],
        json!([
            {"provider": "claude", "turns": 2},
            {"provider": "codex", "turns": 2},
            {"provider": "antigravity", "turns": 1},
        ])
    );
}

#[test]
fn antigravity_is_grouped_by_model_and_has_no_cost() {
    let f = fixture();
    f.run("antigravity", "ok", Some("gemini-pro"), Some([100, 10, 60]));
    f.run("antigravity", "ok", Some("gemini-pro"), Some([50, 5, 0]));
    f.run("antigravity", "ok", None, Some([7, 3, 0]));

    assert_eq!(
        f.usage()["models"],
        json!([
            {"provider": "antigravity", "model": "gemini-pro", "turns": 2,
             "input_tokens": 210, "cached_tokens": 60, "output_tokens": 15, "cost_usd": null},
            {"provider": "antigravity", "model": null, "turns": 1,
             "input_tokens": 7, "cached_tokens": 0, "output_tokens": 3, "cost_usd": null},
        ])
    );
}

#[test]
fn models_are_ordered_by_provider_then_output_then_name() {
    let f = fixture();
    f.run("antigravity", "ok", Some("gemini"), Some([1, 99, 0]));
    let turn = f.run("claude_code", "ok", None, None);
    f.model(turn, "claude-b", [1, 10, 0, 0], None);
    f.model(turn, "claude-a", [1, 10, 0, 0], None);
    f.model(turn, "claude-big", [1, 500, 0, 0], None);
    let order: Vec<String> = f.usage()["models"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["model"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(order, ["claude-big", "claude-a", "claude-b", "gemini"]);
}

#[test]
fn running_runs_and_other_rooms_are_left_out() {
    let f = fixture();
    let running = f.run("claude_code", "running", None, None);
    f.model(running, "claude-opus-5-5", [1, 1, 0, 0], Some(1.0));
    f.run("codex", "running", None, None);
    f.run("antigravity", "running", Some("gemini"), Some([1, 1, 0]));

    let other = f.hub.create_room("", "Other", None, "review").unwrap();
    let other_room = {
        let conn = f.hub.conn();
        crate::hub::room_id(&conn, &other.code).unwrap()
    };
    let elsewhere = f.run_in(other_room, "claude_code", "ok", None, None);
    f.model(elsewhere, "claude-opus-5-5", [9, 9, 0, 0], Some(9.0));
    f.run_in(other_room, "codex", "ok", None, None);

    assert_eq!(f.usage(), json!({"models": [], "unmeasured": []}));
}

#[test]
fn an_unknown_room_is_not_found() {
    let f = fixture();
    let error = f.hub.room_usage("nope").unwrap_err();
    assert!(error.is::<RoomNotFound>());
}
