//! Versioned profiles and completion gates for task plans.
mod context;
mod evaluator;
mod gates;
mod profile;
mod registry;
mod validator;
pub(crate) mod verification;

mod profiles;

pub(crate) use evaluator::{
    Completion, check, clear_completion, pending_completion, pending_in_room, reset_gate_state,
    save_completion, save_pending_completion_reply, waiting_rooms,
};
pub(crate) use profile::HarnessProfile;
pub(crate) use profiles::software;
pub(crate) use validator::ValidatedProfile;
