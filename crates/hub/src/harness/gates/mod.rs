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

#[derive(Debug, PartialEq, Eq)]
pub(super) enum GateResult {
    Pass,
    Wait(WaitFor, String),
    Reject(String),
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum WaitFor {
    User,
    Provider {
        /// A label checked by the evaluator, or None when the gate checks eligibility.
        label: Option<String>,
    },
}
