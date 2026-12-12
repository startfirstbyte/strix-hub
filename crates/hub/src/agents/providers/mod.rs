//! Adapters for the CLIs used by the shared agent runner.

pub(super) mod antigravity;
#[cfg(any(windows, test))]
pub(super) mod antigravity_review;
pub(super) mod claude;
pub(super) mod codex;
pub(super) mod review_rpc;
