mod evidence;
mod fix_rounds;
mod independent_review;

pub(in crate::harness) use evidence::Evidence;
pub(in crate::harness) use fix_rounds::FixRounds;
pub(in crate::harness) use independent_review::IndependentReview;
pub(in crate::harness::profiles::software) use independent_review::NO_REVIEWER;

use anyhow::Result;
use serde_json::Value;

use crate::harness::{
    context::GateContext,
    gates::{Gate, GateResult, WaitFor},
};

fn validate_no_params(params: &Value) -> Result<()> {
    anyhow::ensure!(params.is_null(), "This gate does not take parameters");
    Ok(())
}
