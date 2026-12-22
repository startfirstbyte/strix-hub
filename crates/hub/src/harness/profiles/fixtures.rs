//! Test profiles exercise the registry without registering a production gate.
use anyhow::{Result, bail};
use rusqlite::params;
use serde_json::{Value, json};

use crate::hub::{Hub, NewRoomProvider};

use crate::harness::{
    HarnessProfile,
    context::GateContext,
    gates::{Gate, GateResult, WaitFor},
    profile::{GateSpec, OnStuck, StepDef, default_timeout},
};

pub(in crate::harness) const GATES: &[&dyn Gate] =
    &[&MockGate("mock-check"), &MockGate("mock-review")];

struct MockGate(&'static str);

impl Gate for MockGate {
    fn id(&self) -> &'static str {
        self.0
    }

    fn version(&self) -> u32 {
        1
    }

    fn validate(&self, params: &Value) -> Result<()> {
        match params["mode"].as_str() {
            Some("pass" | "reject" | "user") => Ok(()),
            Some("peer") if params["label"].is_string() => Ok(()),
            Some("step") if params["step"].is_string() => Ok(()),
            _ => bail!("Expected a mock gate mode and its required parameters"),
        }
    }

    fn check(&self, context: &GateContext, params: &Value) -> Result<GateResult> {
        Ok(match params["mode"].as_str() {
            Some("pass") => GateResult::Pass,
            Some("reject") => GateResult::Reject("Mock check rejected completion".into()),
            Some("user") if context.user_approved => GateResult::Pass,
            Some("user") => GateResult::Wait(WaitFor::User, "Mock check needs a decision".into()),
            Some("step") => {
                let done: bool = context.queries().query_row(
                    "SELECT EXISTS(SELECT 1 FROM tasks peer JOIN tasks current USING(plan_id)
                      WHERE current.id = ?1 AND peer.step_id = ?2 AND peer.status = 'done'
                        AND NOT EXISTS (SELECT 1 FROM temp.pending_results r WHERE r.task_id = peer.id))",
                    params![context.task_id, params["step"].as_str().unwrap()],
                    |row| row.get(0),
                )?;
                if done {
                    GateResult::Pass
                } else {
                    GateResult::Wait(WaitFor::User, "Mock check needs the other step".into())
                }
            }
            Some("peer") => GateResult::Wait(
                WaitFor::Provider {
                    label: Some(params["label"].as_str().unwrap().into()),
                },
                "Mock check needs a peer".into(),
            ),
            _ => bail!("Invalid mock gate mode"),
        })
    }
}

fn build_profile(id: &str, input: &str, output: &str) -> HarnessProfile {
    HarnessProfile {
        id: id.into(),
        version: 1,
        steps: vec![
            StepDef {
                id: input.into(),
                label: "Planning".into(),
                instructions: "Build the mock inputs.".into(),
                after: vec![],
                gates: vec![],
            },
            StepDef {
                id: output.into(),
                label: "Design".into(),
                instructions: "Placeholder for a capability supplied by a follow-up profile."
                    .into(),
                after: vec![input.into()],
                gates: vec![GateSpec {
                    id: "mock-check".into(),
                    params: json!({"mode": "pass"}),
                    on_stuck: OnStuck::AskUser,
                    timeout_secs: default_timeout(),
                }],
            },
        ],
    }
}

fn test_room() -> (Hub, String, String) {
    let hub = Hub::new(crate::db::open_in_memory().unwrap());
    let label_ids = hub
        .list_labels()
        .unwrap()
        .into_iter()
        .map(|label| label.id)
        .collect();
    let dir = tempfile::tempdir().unwrap();
    let room = hub
        .create_labels_room(
            dir.path().to_str().unwrap(),
            &[NewRoomProvider {
                provider: "codex".into(),
                master: true,
                label_ids,
                model: None,
                effort: None,
            }],
        )
        .unwrap();
    let key = hub
        .conn()
        .query_row(
            "SELECT session_key FROM members WHERE room_id = ?1",
            [room.id],
            |row| row.get(0),
        )
        .unwrap();
    (hub, room.code, key)
}

#[test]
fn mock_profiles_persist_dependency_graph_and_gate_versions() {
    let (hub, room, key) = test_room();
    for profile in [
        build_profile("software", "specify", "mock-tool-check"),
        build_profile("video", "storyboard", "mock-video-render"),
        build_profile("research", "outline", "mock-evidence-review"),
    ] {
        hub.create_profile_tasks(&key, &profile).unwrap();
        let edges: Vec<(String, String)> = hub
            .conn()
            .prepare(
                "SELECT downstream.step_id, upstream.step_id
             FROM task_deps d
             JOIN tasks downstream ON downstream.id = d.task_id
             JOIN tasks upstream ON upstream.id = d.depends_on
             JOIN plan_harness h ON h.plan_id = downstream.plan_id AND h.plan_id = upstream.plan_id
             WHERE h.profile_id = ?1 AND h.profile_version = ?2",
            )
            .unwrap()
            .query_map(params![profile.id, profile.version], |row| {
                Ok((row.get(0)?, row.get(1)?))
            })
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        assert_eq!(
            edges,
            [(profile.steps[1].id.clone(), profile.steps[0].id.clone())]
        );
        let gates: Vec<(String, u32)> = hub
            .conn()
            .prepare(
                "SELECT g.gate_id, g.version FROM plan_gate_versions g
             JOIN plan_harness h ON h.plan_id = g.plan_id WHERE h.profile_id = ?1",
            )
            .unwrap()
            .query_map([&profile.id], |row| Ok((row.get(0)?, row.get(1)?)))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        assert_eq!(gates, [("mock-check".into(), 1)]);
    }
    assert_eq!(hub.room_tasks(&room).unwrap().len(), 3);
}

#[test]
fn invalid_profiles_report_unknown_gates_parameters_labels_and_cycles() {
    let (hub, room, key) = test_room();
    let base = build_profile("test", "first", "second");
    type InvalidCase = (fn(&mut HarnessProfile), &'static str);
    let cases: [InvalidCase; 4] = [
        (
            |p: &mut HarnessProfile| p.steps[1].gates[0].id = "unknown".into(),
            "Unknown gate",
        ),
        (
            |p: &mut HarnessProfile| p.steps[1].gates[0].params = Value::Null,
            "Invalid parameters",
        ),
        (
            |p: &mut HarnessProfile| p.steps[1].label = "unknown".into(),
            "Unknown label",
        ),
        (
            |p: &mut HarnessProfile| p.steps[0].after.push("second".into()),
            "dependency cycle",
        ),
    ];
    for (modify, expected) in cases {
        let mut profile = base.clone();
        modify(&mut profile);
        let Err(error) = hub.create_profile_tasks(&key, &profile) else {
            panic!("Expected {expected}");
        };
        assert!(error.to_string().contains(expected), "{error:#}");
        assert!(hub.room_tasks(&room).unwrap().is_empty());
    }
}
