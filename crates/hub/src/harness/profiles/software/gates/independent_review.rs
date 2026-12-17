use anyhow::Result;
use serde_json::Value;

use super::super::verification;
use super::{Gate, GateContext, GateResult, WaitFor, validate_no_params};

pub(in crate::harness) struct IndependentReview;

impl Gate for IndependentReview {
    fn id(&self) -> &'static str {
        "independent_review"
    }
    fn version(&self) -> u32 {
        1
    }
    fn validate(&self, params: &Value) -> Result<()> {
        validate_no_params(params)
    }

    fn check(&self, context: &GateContext, _: &Value) -> Result<GateResult> {
        let queries = context.queries();
        let task = context.task_id;
        if verification::latest_review(queries, task)?.is_some_and(|review| review.approved())
            || !verification::has_reviewer(queries, task)?
        {
            return Ok(GateResult::Pass);
        }
        Ok(GateResult::Wait(
            WaitFor::Provider { label: None },
            "Waiting for independent review by a different provider".into(),
        ))
    }
}

#[cfg(test)]
#[test]
fn waits_for_a_different_provider_to_approve() {
    let conn = verification::gate_fixture();
    let context = GateContext::new(&conn, 1, false);
    assert!(matches!(
        IndependentReview.check(&context, &Value::Null).unwrap(),
        GateResult::Wait(WaitFor::Provider { label: None }, _)
    ));
    assert_eq!(verification::assign_review(&conn, 1).unwrap(), Some((2, 1)));
    verification::submit_review(&conn, 1, 2, 1, &[]).unwrap();
    assert_eq!(
        IndependentReview.check(&context, &Value::Null).unwrap(),
        GateResult::Pass
    );
}
