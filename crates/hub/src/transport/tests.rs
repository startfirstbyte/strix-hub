use super::*;

#[test]
fn mcp_sessions_outlive_the_longest_tool_call() {
    let keep_alive = session_manager().session_config.keep_alive;
    assert!(
        keep_alive.is_some_and(|idle| idle > MCP_CALL_BUDGET),
        "{keep_alive:?}"
    );
}
