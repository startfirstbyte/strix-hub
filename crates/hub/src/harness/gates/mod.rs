//! Gate contract. Implementations are registered at build time.
use anyhow::Result;
use serde_json::Value;

use super::context::GateContext;

pub(super) trait Gate: Sync {
    fn id(&self) -> &'static str;
    fn version(&self) -> u32;
    fn validate(&self, params: &Value) -> Result<()>;
    fn check(&self, context: &GateContext, params: &Value) -> Result<GateResult>;
}

mod evidence;
mod fix_rounds;
mod independent_review;

pub(super) use evidence::Evidence;
pub(super) use fix_rounds::FixRounds;
pub(super) use independent_review::IndependentReview;

fn validate_no_params(params: &Value) -> Result<()> {
    anyhow::ensure!(params.is_null(), "This gate does not take parameters");
    Ok(())
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum GateResult {
    Pass,
    Wait(WaitFor, String),
    Reject(String),
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum WaitFor {
    User,
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "retained for label-based gates")
    )]
    Provider {
        label: String,
    },
    IndependentReviewer,
}
