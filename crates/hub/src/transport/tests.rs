use super::*;

#[test]
fn mcp_sessions_outlive_the_longest_tool_call() {
    let keep_alive = session_manager().session_config.keep_alive;
    assert!(
        keep_alive.is_some_and(|idle| idle > MCP_CALL_BUDGET),
        "{keep_alive:?}"
    );
}

/// Rule C5: the approval wait, a server start and one call, and a margin.
#[test]
fn mcp_call_budget_covers_a_slow_external_tool() {
    assert_eq!(MCP_CALL_BUDGET.as_secs(), 660);
}
