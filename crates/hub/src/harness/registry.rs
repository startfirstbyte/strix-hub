use super::gates::Gate;

#[cfg(not(test))]
const GATES: &[&dyn Gate] = &[];
#[cfg(test)]
const GATES: &[&dyn Gate] = super::profiles::GATES;

pub(super) fn get(id: &str) -> Option<&'static dyn Gate> {
    GATES.iter().copied().find(|gate| gate.id() == id)
}
