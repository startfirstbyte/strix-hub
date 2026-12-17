/// Detect cycles among dependencies represented by indices into the same batch.
pub(crate) fn has_cycle(deps: &[Vec<usize>]) -> bool {
    // 0 is not yet visited, 1 is visiting, 2 is done.
    fn visit(u: usize, deps: &[Vec<usize>], state: &mut [u8]) -> bool {
        state[u] = 1;
        for &v in &deps[u] {
            if state[v] == 1 || (state[v] == 0 && visit(v, deps, state)) {
                return true;
            }
        }
        state[u] = 2;
        false
    }
    let mut state = vec![0u8; deps.len()];
    (0..deps.len()).any(|i| state[i] == 0 && visit(i, deps, &mut state))
}
