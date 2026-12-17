//! Test profiles exercise the registry without registering a production gate.
use anyhow::{Result, bail};
use serde_json::{Value, json};

use super::{
    HarnessProfile,
    context::GateContext,
    gates::{Gate, GateResult, WaitFor},
    profile::{GateSpec, OnStuck, StepDef, default_timeout},
};

pub(super) const GATES: &[&dyn Gate] = &[&MockGate("mock-check"), &MockGate("mock-review")];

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
            Some("step") if context.step_is_done(params["step"].as_str().unwrap())? => {
                GateResult::Pass
            }
            Some("step") => {
                GateResult::Wait(WaitFor::User, "Mock check needs the other step".into())
            }
            Some("peer") => GateResult::Wait(
                WaitFor::Provider {
                    label: params["label"].as_str().unwrap().into(),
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

#[test]
fn mock_profiles_validate_and_build_a_dag() {
    let conn = crate::db::open_in_memory().unwrap();
    for profile in [
        build_profile("software", "specify", "mock-tool-check"),
        build_profile("video", "storyboard", "mock-video-render"),
        build_profile("research", "outline", "mock-evidence-review"),
    ] {
        let valid = super::ValidatedProfile::new(&conn, &profile).unwrap();
        let tasks = valid.tasks();
        assert_eq!(tasks[1].after, Some(vec![profile.steps[0].id.clone()]));
    }
}

#[test]
fn invalid_profiles_report_unknown_gates_parameters_labels_and_cycles() {
    let conn = crate::db::open_in_memory().unwrap();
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
        let Err(error) = super::ValidatedProfile::new(&conn, &profile) else {
            panic!("Expected {expected}");
        };
        assert!(error.to_string().contains(expected), "{error:#}");
    }
}
