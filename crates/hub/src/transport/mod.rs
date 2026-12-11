//! Router HTTP và MCP của Hub.

pub mod api;
pub mod auth;
pub mod mcp;

use std::sync::Arc;

use axum::{Router, middleware};
use rmcp::transport::streamable_http_server::{
    StreamableHttpServerConfig, StreamableHttpService, session::local::LocalSessionManager,
};
use tokio_util::sync::CancellationToken;

use crate::hub::Hub;

use self::{auth::Guard, mcp::HubMcp};

/// Dựng toàn bộ router: `/mcp` cho agent do Strix mở, `/api` cho người dùng.
pub fn app(hub: Arc<Hub>, token: &str, ct: CancellationToken) -> Router {
    let mcp_hub = hub.clone();
    let config = StreamableHttpServerConfig::default().with_cancellation_token(ct);
    let mcp = StreamableHttpService::new(
        move || Ok(HubMcp::new(mcp_hub.clone())),
        Arc::new(LocalSessionManager::default()),
        config,
    );
    let guard = Guard {
        token_hash: auth::hash(token),
    };
    let protected = Router::new()
        .route_service("/mcp", mcp)
        .nest("/api", api::router(hub))
        .layer(middleware::from_fn_with_state(guard, auth::require_token));
    Router::new().merge(protected)
}
