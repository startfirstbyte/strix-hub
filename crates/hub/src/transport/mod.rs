//! The hub's HTTP and MCP routers.

pub mod api;
pub mod auth;
pub(crate) mod mcp;

#[cfg(test)]
mod tests;

use std::{sync::Arc, time::Duration};

use axum::{Router, middleware};
use rmcp::transport::streamable_http_server::{
    StreamableHttpServerConfig, StreamableHttpService, session::local::LocalSessionManager,
};
use tokio_util::sync::CancellationToken;

use crate::hub::Hub;
use crate::permissions::MCP_CALL_BUDGET;

use self::{auth::Guard, mcp::HubMcp};

/// Build the entire router: `/mcp` for the agent opened by Strix, `/api` for the user.
pub fn app(hub: Arc<Hub>, token: &str, ct: CancellationToken) -> Router {
    app_with_agent_token(hub, token, token, ct)
}

/// Like `app`, with a separate token for agents that only opens `/mcp`.
pub fn app_with_agent_token(
    hub: Arc<Hub>,
    token: &str,
    agent_token: &str,
    ct: CancellationToken,
) -> Router {
    let mcp_hub = hub.clone();
    let config = StreamableHttpServerConfig::default().with_cancellation_token(ct);
    let mcp = StreamableHttpService::new(
        move || Ok(HubMcp::new(mcp_hub.clone())),
        Arc::new(session_manager()),
        config,
    );
    let user = Guard {
        token_hashes: vec![auth::hash(token)],
    };
    let agents = Guard {
        token_hashes: vec![auth::hash(token), auth::hash(agent_token)],
    };
    let mcp = Router::new()
        .route_service("/mcp", mcp)
        .layer(middleware::from_fn_with_state(agents, auth::require_token));
    let api = Router::new()
        .nest("/api", api::router(hub))
        .layer(middleware::from_fn_with_state(user, auth::require_token));
    Router::new().merge(mcp).merge(api)
}

/// rmcp closes a session after 300 s without traffic by default. That is shorter than a call that
/// waits for approval and then runs a script, so keep the session open longer than the call budget.
fn session_manager() -> LocalSessionManager {
    let mut manager = LocalSessionManager::default();
    manager.session_config.keep_alive = Some(MCP_CALL_BUDGET + Duration::from_secs(60));
    manager
}
