use anyhow::Result;
use serde_json::Value;

use super::{Gate, GateContext, GateResult, validate_no_params};
#[cfg(test)]
use crate::harness::verification;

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
        Ok(match context.missing_evidence()? {
            Some(reason) => GateResult::Reject(reason),
            None => GateResult::Pass,
        })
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
