use super::gates::{self, Gate};

const GATES: &[&dyn Gate] = &[
    &gates::Evidence,
    &gates::IndependentReview,
    &gates::FixRounds,
];

pub(super) fn get(id: &str) -> Option<&'static dyn Gate> {
    let gates = GATES.iter().copied();
    #[cfg(test)]
    let gates = gates.chain(super::profiles::fixtures::GATES.iter().copied());
    gates.into_iter().find(|gate| gate.id() == id)
}
