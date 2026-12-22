use anyhow::Result;
use serde_json::Value;

use super::super::verification;
use super::{Gate, GateContext, GateResult, WaitFor, validate_no_params};

pub(in crate::harness) struct FixRounds;

impl Gate for FixRounds {
    fn id(&self) -> &'static str {
        "fix_rounds"
    }
    fn version(&self) -> u32 {
        1
    }
    fn validate(&self, params: &Value) -> Result<()> {
        validate_no_params(params)
    }

    fn check(&self, context: &GateContext, _: &Value) -> Result<GateResult> {
        let review = verification::latest_review(context.queries(), context.task_id)?;
        let Some((round, findings)) = review
            .as_ref()
            .and_then(|review| Some((review.round, review.final_findings()?)))
        else {
            return Ok(GateResult::Pass);
        };
        Ok(GateResult::Wait(
            WaitFor::User,
            format!(
                "Independent review round {round} left open findings. Choose Request review to have them fixed and reviewed again, or Mark done to accept them:\n- {}",
                findings.join("\n- ")
            ),
        ))
    }
}

#[cfg(test)]
#[test]
fn reports_open_findings_only_when_second_review_requests_changes() {
    let conn = verification::gate_fixture();
    let context = GateContext::new(&conn, 1, false);
    let find = ["Missing boundary case".to_owned()];
    assert_eq!(verification::assign_review(&conn, 1).unwrap(), Some((2, 1)));
    verification::submit_review(&conn, 1, 2, 1, &find).unwrap();
    assert_eq!(
        FixRounds.check(&context, &Value::Null).unwrap(),
        GateResult::Pass
    );
    assert_eq!(verification::assign_review(&conn, 1).unwrap(), Some((2, 2)));
    verification::submit_review(&conn, 1, 2, 2, &find).unwrap();
    assert!(
        matches!(FixRounds.check(&context, &Value::Null).unwrap(), GateResult::Wait(WaitFor::User, reason) if reason.contains(&find[0]))
    );
}
