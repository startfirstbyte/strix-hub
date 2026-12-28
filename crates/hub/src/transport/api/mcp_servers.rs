//! Desktop management of local MCP commands.
use super::{ApiResult, blocking_json};
use crate::{
    Hub,
    mcp_servers::{Draft, ListedServer, Policy, Server, client::Status},
};
use axum::{
    Json, Router,
    extract::{Path, Request, State},
    http::StatusCode,
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::Arc;

pub(super) fn routes(hub: Arc<Hub>) -> Router<Arc<Hub>> {
    Router::new()
        .route("/mcp-servers", post(create))
        .route("/mcp-servers/{id}", post(edit).delete(remove))
        .route("/mcp-servers/{id}/enabled", post(enabled))
        .route("/mcp-servers/{id}/confirm", post(confirm))
        .route("/mcp-servers/{id}/policy", post(policy))
        .route("/mcp-servers/{id}/test", post(test_server))
        .route_layer(middleware::from_fn_with_state(hub, owner))
        .route("/mcp-servers", get(list))
}

async fn owner(State(h): State<Arc<Hub>>, req: Request, next: Next) -> Response {
    if !req
        .headers()
        .get("x-strix-owner")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|k| h.is_owner_key(k))
    {
        return (
            StatusCode::FORBIDDEN,
            Json(json!({"error":"Only the Strix desktop app can change or test MCP servers."})),
        )
            .into_response();
    }
    next.run(req).await
}

// The signed representation includes a credential reference. Keep it internal.
fn public(server: &Server) -> Value {
    json!({
        "id": server.id, "name": server.name, "command": server.command,
        "args": server.args, "env_names": server.env_names, "shared": server.shared,
        "enabled": server.enabled, "revision": server.revision,
        "policies": server.policies, "tools": server.tools
    })
}

async fn list(State(h): State<Arc<Hub>>) -> ApiResult {
    let mut rows = Vec::new();
    for entry in h.run_blocking(Hub::list_mcp_servers).await? {
        let (id, mut row) = match entry {
            ListedServer::Invalid { id, name } => {
                (id, json!({"id":id,"name":name,"trust":"invalid"}))
            }
            ListedServer::Valid {
                server,
                state,
                digest,
            } => {
                let mut row = public(&server);
                row["trust"] = json!(state);
                row["digest"] = json!(digest);
                (server.id, row)
            }
        };
        let mut statuses = Vec::new();
        for (folder, status) in h.mcp_clients.status(id).await {
            let (state, error) = match status {
                Status::Connected => ("connected", None),
                Status::Starting => ("starting", None),
                Status::Stopped => ("stopped", None),
                // Never forward a server-controlled stderr tail.
                Status::Failed(message) => (
                    "failed",
                    Some(
                        message
                            .split(": ")
                            .next()
                            .unwrap_or("MCP failure")
                            .to_owned(),
                    ),
                ),
            };
            statuses
                .push(json!({"folder":folder.to_string_lossy(),"state":state,"last_error":error}));
        }
        row["status"] = Value::Array(statuses);
        rows.push(row);
    }
    Ok(Json(Value::Array(rows)))
}

async fn create(State(h): State<Arc<Hub>>, Json(draft): Json<Draft>) -> ApiResult {
    blocking_json(h, move |h| Ok(public(&h.create_mcp_server(draft)?))).await
}

// Finish process cleanup even if the desktop drops its HTTP request.
async fn change(
    h: Arc<Hub>,
    id: i64,
    stop: bool,
    work: impl FnOnce(&Hub) -> anyhow::Result<Value> + Send + 'static,
) -> ApiResult {
    tokio::spawn(async move {
        let result = h.run_blocking(work).await?;
        if stop {
            h.mcp_clients.stop(id).await;
        }
        Ok(Json(result))
    })
    .await?
}

async fn edit(
    State(h): State<Arc<Hub>>,
    Path(id): Path<i64>,
    Json(draft): Json<Draft>,
) -> ApiResult {
    change(h, id, true, move |h| {
        Ok(public(&h.update_mcp_server(id, draft)?))
    })
    .await
}

async fn remove(State(h): State<Arc<Hub>>, Path(id): Path<i64>) -> ApiResult {
    change(h, id, true, move |h| {
        h.delete_mcp_server(id)?;
        Ok(json!({"id":id}))
    })
    .await
}

#[derive(Deserialize)]
struct Enabled {
    enabled: bool,
}

async fn enabled(
    State(h): State<Arc<Hub>>,
    Path(id): Path<i64>,
    Json(body): Json<Enabled>,
) -> ApiResult {
    change(h, id, !body.enabled, move |h| {
        Ok(public(&h.set_enabled(id, body.enabled)?))
    })
    .await
}

#[derive(Deserialize)]
struct Confirmation {
    digest: String,
}

async fn confirm(
    State(h): State<Arc<Hub>>,
    Path(id): Path<i64>,
    Json(body): Json<Confirmation>,
) -> ApiResult {
    blocking_json(h, move |h| Ok(public(&h.confirm(id, &body.digest)?))).await
}

#[derive(Deserialize)]
struct Choice {
    revision: i64,
    tool: String,
    policy: Policy,
    read_only: bool,
}

async fn policy(
    State(h): State<Arc<Hub>>,
    Path(id): Path<i64>,
    Json(body): Json<Choice>,
) -> ApiResult {
    blocking_json(h, move |h| {
        Ok(public(&h.set_cached_policy(
            id,
            body.revision,
            &body.tool,
            body.policy,
            body.read_only,
        )?))
    })
    .await
}

#[derive(Deserialize)]
struct Project {
    project: i64,
}

async fn test_server(
    State(h): State<Arc<Hub>>,
    Path(id): Path<i64>,
    Json(body): Json<Project>,
) -> ApiResult {
    let folder = h
        .run_blocking(move |h| h.project_folder(body.project))
        .await?;
    tokio::spawn(async move { h.test_mcp_server(id, std::path::Path::new(&folder)).await })
        .await?
        .map_err(|_| {
            anyhow::anyhow!("MCP test failed. Check the server status and project folder.")
        })?;
    Ok(Json(json!({"id":id})))
}
