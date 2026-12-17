use anyhow::Result;
use serde_json::Value;

use super::super::verification;
use super::{Gate, GateContext, GateResult, validate_no_params};

pub(in crate::harness) struct Evidence;

impl Gate for Evidence {
    fn id(&self) -> &'static str {
        "evidence"
    }
    fn version(&self) -> u32 {
        1
    }
    fn validate(&self, params: &Value) -> Result<()> {
        validate_no_params(params)
    }

    fn check(&self, context: &GateContext, _: &Value) -> Result<GateResult> {
        anyhow::ensure!(
            verification::criteria(context.queries(), context.task_id)?.is_some(),
            "Evidence gate needs acceptance criteria"
        );
        Ok(
            match verification::missing_evidence(context.queries(), context.task_id)? {
                Some(reason) => GateResult::Reject(reason),
                None => GateResult::Pass,
            },
        )
    }
}

#[cfg(test)]
#[test]
fn checks_every_criterion_against_saved_evidence() {
    let conn = verification::gate_fixture();
    let context = GateContext::new(&conn, 1, false);
    assert!(
        matches!(Evidence.check(&context, &Value::Null).unwrap(), GateResult::Reject(reason) if reason.contains("Criterion"))
    );
    let entries: Vec<verification::Evidence> =
        serde_json::from_value(serde_json::json!([{"criterion": 1, "detail": "Test passed"}]))
            .unwrap();
    verification::submit_evidence(&conn, 1, &entries).unwrap();
    assert_eq!(
        Evidence.check(&context, &Value::Null).unwrap(),
        GateResult::Pass
    );
}
