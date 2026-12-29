//! Desktop management of local MCP commands.
use super::{ApiResult, blocking_json};
use crate::{
    Hub,
    mcp_servers::{Draft, ListedServer, Policy, ProcessFailed, Server, client::Status},
};
use axum::{
    Json, Router,
    extract::{Path, Request, State},
    http::StatusCode,
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{delete, get, post},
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
        .route("/mcp-servers/{id}/error-output", post(error_output))
        .route("/mcp-server-proposals/{id}", delete(dismiss_proposal))
        .route_layer(middleware::from_fn_with_state(hub, owner))
        .route("/mcp-servers", get(list))
        .route("/mcp-server-proposals", get(proposals))
}

async fn proposals(State(h): State<Arc<Hub>>) -> ApiResult {
    blocking_json(h, Hub::list_mcp_proposals).await
}

async fn dismiss_proposal(State(h): State<Arc<Hub>>, Path(id): Path<i64>) -> ApiResult {
    blocking_json(h, move |h| {
        h.dismiss_mcp_proposal(id)?;
        Ok(json!({"id":id}))
    })
    .await
}

async fn owner(State(h): State<Arc<Hub>>, req: Request, next: Next) -> Response {
    if !req
        .headers()
        .get("x-strix-owner")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|k| h.is_owner_key(k))
    {
        tracing::warn!("Rejected MCP management request without desktop authorization");
        return (
            StatusCode::FORBIDDEN,
            Json(json!({"error":"Only the Strix desktop app can change or test MCP servers."})),
        )
            .into_response();
    }
    next.run(req).await
}

// Serde rejection text can quote credentials from a malformed request.
struct McpJson<T>(T);
impl<T: serde::de::DeserializeOwned> axum::extract::FromRequest<Arc<Hub>> for McpJson<T> {
    type Rejection = super::ApiError;
    async fn from_request(req: Request, state: &Arc<Hub>) -> Result<Self, Self::Rejection> {
        Json::<T>::from_request(req, state)
            .await
            .map(|Json(body)| Self(body))
            .map_err(|_| super::ApiError::BadRequest("Invalid MCP server request".into()))
    }
}

// Keep the fixed client error and discard the server's stderr tail.
fn failure_message(message: &str) -> &str {
    message.split_once(": ").map_or(message, |(kind, _)| kind)
}

// The signed representation includes a credential reference. Keep it internal.
fn public(server: &Server) -> anyhow::Result<Value> {
    let mut fingerprints = serde_json::Map::new();
    if let Some(Value::Array(tools)) = &server.tools {
        for tool in tools {
            // The first definition of a name wins, as in `set_cached_policy` and the gate.
            if let Some(name) = tool["name"].as_str()
                && !fingerprints.contains_key(name)
            {
                let fingerprint = crate::mcp_servers::fingerprint(tool)?;
                fingerprints.insert(name.to_owned(), Value::String(fingerprint));
            }
        }
    }
    Ok(json!({
        "id": server.id, "name": server.name, "command": server.command,
        "args": server.args, "env_names": server.env_names, "shared": server.shared,
        "enabled": server.enabled, "revision": server.revision,
        "policies": server.policies, "tools": server.tools, "tool_fingerprints":fingerprints
    }))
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
                let mut row = public(&server)?;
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
                Status::Failed(message) => ("failed", Some(failure_message(&message).to_owned())),
            };
            statuses
                .push(json!({"folder":folder.to_string_lossy(),"state":state,"last_error":error}));
        }
        row["status"] = Value::Array(statuses);
        rows.push(row);
    }
    Ok(Json(Value::Array(rows)))
}

/// What each failed process wrote to stderr. A POST, because the desktop sends its owner key only
/// with changes, and stderr can hold what `list` must not show to every holder of the user token.
async fn error_output(State(h): State<Arc<Hub>>, Path(id): Path<i64>) -> ApiResult {
    let mut failed = Vec::new();
    for (folder, status) in h.mcp_clients.status(id).await {
        if let Status::Failed(message) = status {
            failed.push(json!({
                "folder": folder.to_string_lossy(),
                "output": ProcessFailed(message).output(),
            }));
        }
    }
    Ok(Json(Value::Array(failed)))
}

async fn create(State(h): State<Arc<Hub>>, McpJson(draft): McpJson<Draft>) -> ApiResult {
    blocking_json(h, move |h| public(&h.create_mcp_server(draft)?)).await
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
    McpJson(draft): McpJson<Draft>,
) -> ApiResult {
    change(h, id, true, move |h| {
        public(&h.update_mcp_server(id, draft)?)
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
    McpJson(body): McpJson<Enabled>,
) -> ApiResult {
    change(h, id, !body.enabled, move |h| {
        public(&h.set_enabled(id, body.enabled)?)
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
    McpJson(body): McpJson<Confirmation>,
) -> ApiResult {
    blocking_json(h, move |h| public(&h.confirm(id, &body.digest)?)).await
}

#[derive(Deserialize)]
struct Choice {
    revision: i64,
    tool: String,
    fingerprint: String,
    policy: Policy,
    read_only: bool,
}

async fn policy(
    State(h): State<Arc<Hub>>,
    Path(id): Path<i64>,
    McpJson(body): McpJson<Choice>,
) -> ApiResult {
    blocking_json(h, move |h| {
        public(&h.set_cached_policy(
            id,
            body.revision,
            &body.tool,
            body.policy,
            body.read_only,
            &body.fingerprint,
        )?)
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
    McpJson(body): McpJson<Project>,
) -> ApiResult {
    tokio::spawn(async move {
        let folder = h
            .run_blocking(move |h| h.project_folder(body.project))
            .await?;
        h.test_mcp_server(id, std::path::Path::new(&folder)).await
    })
    .await?
    .map_err(|error| {
        tracing::warn!(server = id, "MCP server test failed");
        if error.is::<crate::hub::ProjectNotFound>()
            || error.is::<crate::mcp_servers::McpServerNotFound>()
        {
            return error;
        }
        anyhow::anyhow!("{}", failure_message(&error.to_string()))
    })?;
    Ok(Json(json!({"id":id})))
}
