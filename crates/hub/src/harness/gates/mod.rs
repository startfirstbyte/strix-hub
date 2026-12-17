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
#[cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "production gates are supplied by follow-up profiles"
    )
)]
pub(super) enum GateResult {
    Pass,
    /// An explicit room decision or an eligible peer with the specified label.
    Wait(WaitFor, String),
    Reject(String),
}

#[derive(Debug, PartialEq, Eq)]
#[cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "production gates are supplied by follow-up profiles"
    )
)]
pub(super) enum WaitFor {
    User,
    Provider { label: String },
}
