//! Run the actual Hub over a temporary port, connect the two agents via MCP Streamable HTTP,
//! The user controls through the API like the `strix` command would.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::too_many_lines,
    clippy::disallowed_methods,
    reason = "a test may panic, lock directly and run one long scenario"
)]

use std::sync::Arc;

use rmcp::{
    ServiceExt,
    model::{CallToolRequestParams, ClientConfig},
    service::RunningService,
    transport::{
        StreamableHttpClientTransport, streamable_http_client::StreamableHttpClientTransportConfig,
    },
};
use serde_json::{Value, json};
use strix::{app, db, hub::Hub};
use tokio_util::sync::CancellationToken;

const TOKEN: &str = "ah_test_token";
const OWNER: &str = "desktop_owner_key";

#[tokio::test(flavor = "multi_thread")]
async fn agent_token_opens_mcp_but_not_the_user_api() {
    let hub = Arc::new(Hub::new(
        db::open_in_memory().unwrap(),
        "http://127.0.0.1:7777",
    ));
    let ct = CancellationToken::new();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let router = strix::app_with_agent_token(hub, TOKEN, "ah_agent", ct.clone());
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });

    let transport = StreamableHttpClientTransport::from_config(
        StreamableHttpClientTransportConfig::with_uri(format!("{base}/mcp"))
            .auth_header("ah_agent"),
    );
    ClientConfig::default()
        .serve(transport)
        .await
        .expect("agent token connects to MCP");
    let url = format!("{base}/api/rooms");
    let status = tokio::task::spawn_blocking(move || {
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .build()
            .into();
        agent
            .get(&url)
            .header("Authorization", "Bearer ah_agent")
            .call()
            .unwrap()
            .status()
            .as_u16()
    })
    .await
    .unwrap();
    assert_eq!(status, 401);
    ct.cancel();
}

async fn start() -> (String, CancellationToken, Arc<Hub>) {
    start_with_db(db::open_in_memory().unwrap()).await
}

async fn start_with_db(conn: rusqlite::Connection) -> (String, CancellationToken, Arc<Hub>) {
    let hub = Arc::new(Hub::new(conn, "http://127.0.0.1:7777"));
    let ct = CancellationToken::new();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let router = app(hub.clone(), TOKEN, ct.clone());
    let stop = ct.clone();
    tokio::spawn(async move {
        axum::serve(listener, router)
            .with_graceful_shutdown(async move { stop.cancelled_owned().await })
            .await
            .unwrap();
    });
    (format!("http://{addr}"), ct, hub)
}

async fn agent(base: &str) -> RunningService<rmcp::RoleClient, ClientConfig> {
    let t = StreamableHttpClientTransport::from_config(
        StreamableHttpClientTransportConfig::with_uri(format!("{base}/mcp")).auth_header(TOKEN),
    );
    ClientConfig::default()
        .serve(t)
        .await
        .expect("connect to MCP")
}

async fn call_raw(
    c: &RunningService<rmcp::RoleClient, ClientConfig>,
    tool: &'static str,
    args: Value,
) -> (Option<bool>, String) {
    let args = args.as_object().unwrap().clone();
    let r = c
        .call_tool(CallToolRequestParams::new(tool).with_arguments(args))
        .await
        .expect("call the tool");
    let text: String = r
        .content
        .iter()
        .filter_map(|c| c.as_text().map(|t| t.text.clone()))
        .collect();
    (r.is_error, text)
}

async fn call(
    c: &RunningService<rmcp::RoleClient, ClientConfig>,
    tool: &'static str,
    args: Value,
) -> String {
    let (is_error, text) = call_raw(c, tool, args).await;
    assert_ne!(is_error, Some(true), "{tool} failed: {text}");
    text
}

async fn api(base: &str, method: &str, path: &str, body: Value) -> Value {
    let (status, value) = api_response(base, method, path, body).await;
    assert!((200..300).contains(&status), "{path}: {status}: {value}");
    value
}

async fn api_response(base: &str, method: &str, path: &str, body: Value) -> (u16, Value) {
    let url = format!("{base}/api{path}");
    let auth = format!("Bearer {TOKEN}");
    let is_get = method == "GET";
    let is_delete = method == "DELETE";
    tokio::task::spawn_blocking(move || {
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .build()
            .into();
        let mut resp = if is_get {
            agent
                .get(&url)
                .header("Authorization", &auth)
                .call()
                .unwrap()
        } else if is_delete {
            agent
                .delete(&url)
                .header("Authorization", &auth)
                .call()
                .unwrap()
        } else {
            agent
                .post(&url)
                .header("Authorization", &auth)
                .header("X-Strix-Owner", OWNER)
                .send_json(body)
                .unwrap()
        };
        let status = resp.status().as_u16();
        let text = resp.body_mut().read_to_string().unwrap();
        let payload = serde_json::from_str(&text).unwrap_or(Value::String(text));
        (status, payload)
    })
    .await
    .unwrap()
}

/// Create a room without agents through the Hub; the API only creates rooms with providers.
fn plain_room(hub: &Hub, request: Value) -> Value {
    let text = |key: &str| request[key].as_str().unwrap_or_default();
    let folder = request["folder"].as_str();
    json!(
        hub.create_room(text("name"), text("goal"), folder, "review")
            .unwrap()
    )
}

/// Add a member into the room (not opened by Strix) and return (id, member_key).
fn member(hub: &Hub, code: &str, app: &str) -> (i64, String) {
    hub.add_test_member(code, app).unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn two_agents_meet_in_a_room() {
    let (base, ct, hub) = start().await;
    let room = plain_room(
        &hub,
        json!({"name": "Redesign checkout", "goal": "Split the service", "folder": "/tmp/api-server"}),
    );
    let code = room["code"].as_str().unwrap().to_string();

    let a = agent(&base).await;
    let b = agent(&base).await;
    let tools = a.list_all_tools().await.unwrap();
    assert!(tools.iter().any(|t| t.name == "hub_read"));
    assert!(tools.iter().any(|t| t.name == "hub_session_handoff"));
    for removed in ["hub_join", "hub_wait", "hub_handoff"] {
        assert!(tools.iter().all(|t| t.name != removed), "{tools:?}");
    }
    // Agents can load a skill, run its scripts after approval, or propose one, but never edit or
    // switch one.
    let skill_tools: Vec<&str> = tools
        .iter()
        .map(|t| t.name.as_ref())
        .filter(|name| name.contains("skill"))
        .collect();
    assert_eq!(
        skill_tools,
        [
            "hub_skill",
            "hub_skill_document",
            "hub_skill_propose",
            "hub_skill_run"
        ]
    );

    let (ia, ka) = member(&hub, &code, "claude_code");
    let (ib, kb) = member(&hub, &code, "antigravity");
    hub.set_test_labels(ia, &["Planning"]).unwrap();
    hub.set_test_labels(ib, &["Code"]).unwrap();

    // The second member's briefing names its label.
    let got = call(&b, "hub_read", json!({"member_key": kb})).await;
    assert!(got.contains("labels: Code"), "{got}");
    call(&a, "hub_read", json!({"member_key": ka})).await;

    // A skill is off until the user turns it on. Then it is listed and an agent can load it.
    let skill = api(
        &base,
        "POST",
        "/skills",
        json!({"name": "Review", "description": "When reviewing a diff.", "instructions": "Be strict."}),
    )
    .await;
    let skill_id = skill["skill"]["id"].as_i64().unwrap();
    let (is_err, refused) = call_raw(
        &a,
        "hub_skill",
        json!({"member_key": ka, "skill_id": skill_id}),
    )
    .await;
    assert_eq!(is_err, Some(true), "{refused}");
    assert!(refused.contains("is not available"), "{refused}");
    api(
        &base,
        "POST",
        &format!("/skills/{skill_id}/enabled"),
        json!({"enabled": true}),
    )
    .await;
    let listed = call(&a, "hub_read", json!({"member_key": ka})).await;
    assert!(
        listed.contains(&format!("- #{skill_id} Review: When reviewing a diff.")),
        "{listed}"
    );
    let loaded = call(
        &a,
        "hub_skill",
        json!({"member_key": ka, "skill_id": skill_id}),
    )
    .await;
    assert!(
        loaded.starts_with(&format!("Skill #{skill_id}: Review (revision 1)\n"))
            && loaded.ends_with("\n\nBe strict."),
        "{loaded}"
    );

    // The planner sent a plan that mentions the coder; the coder read it.
    let sent = call(
        &a,
        "hub_post",
        json!({"member_key": ka, "text": "PLAN 1 PaymentService @Antigravity"}),
    )
    .await;
    assert!(sent.contains("Agents woken: 1"), "{sent}");
    let heard = call(&b, "hub_read", json!({"member_key": kb})).await;
    assert!(
        heard.contains("#") && heard.contains("PLAN 1 PaymentService"),
        "{heard}"
    );

    // Stranger member_key is denied, not to mention entering the room via link.
    let (is_err, text) = call_raw(&a, "hub_read", json!({"member_key": "mk_khong_co"})).await;
    assert_eq!(is_err, Some(true), "{text}");
    assert!(
        text.contains("Invalid member_key") && !text.contains("link"),
        "{text}"
    );

    let log = api(
        &base,
        "GET",
        &format!("/rooms/{code}/messages"),
        json!(null),
    )
    .await;
    assert!(
        log.as_array()
            .unwrap()
            .iter()
            .any(|m| m["body"] == "PLAN 1 PaymentService @Antigravity")
    );
    ct.cancel();
}

#[tokio::test(flavor = "multi_thread")]
async fn permission_requests_flow_through_api() {
    let (base, ct, hub) = start().await;
    let room = plain_room(
        &hub,
        json!({"name": "Permissions", "goal": "Test permissions", "folder": "/tmp/perm-proj"}),
    );
    let code = room["code"].as_str().unwrap().to_string();
    let project_id = room["project_id"]
        .as_i64()
        .expect("expected a room project_id");

    let a = agent(&base).await;
    let tools = a.list_all_tools().await.unwrap();
    assert!(tools.iter().any(|t| t.name == "hub_permission_request"));
    assert!(tools.iter().any(|t| t.name == "hub_run_command"));
    let (member_id, k) = member(&hub, &code, "claude_code");
    hub.set_test_labels(member_id, &["Code"]).unwrap();

    // Agent requesting permission, user sees request waiting
    let said = call(
        &a,
        "hub_permission_request",
        json!({"member_key": k, "tool": "Bash", "command": "git commit -m done", "reason": "save the work"}),
    )
    .await;
    assert!(said.contains("permission request #"), "{said}");
    let list = api(
        &base,
        "GET",
        &format!("/rooms/{code}/permissions"),
        json!(null),
    )
    .await;
    let first = &list.as_array().unwrap()[0];
    assert_eq!(first["status"], "pending");
    assert_eq!(first["tool_name"], "Bash");
    assert_eq!(first["command"], "git commit -m done");
    let id1 = first["id"].as_i64().unwrap();
    let env = api(&base, "GET", &format!("/rooms/{code}/env"), json!(null)).await;
    assert_eq!(env["pending_permissions"], 1);
    assert_eq!(env["project_id"].as_i64(), Some(project_id));
    let rooms = api(&base, "GET", "/rooms", json!(null)).await;
    assert_eq!(rooms[0]["code"], code);
    assert_eq!(rooms[0]["pending_permissions"], 1);
    let detail = api(&base, "GET", &format!("/rooms/{code}"), json!(null)).await;
    assert_eq!(detail["room"], rooms[0]);

    // Allow once: change the status, no "always" rule
    api(
        &base,
        "POST",
        &format!("/permissions/{id1}"),
        json!({"decision": "once"}),
    )
    .await;
    let list = api(
        &base,
        "GET",
        &format!("/rooms/{code}/permissions"),
        json!(null),
    )
    .await;
    assert_eq!(list[0]["status"], "approved_once");
    let rooms = api(&base, "GET", "/rooms", json!(null)).await;
    assert_eq!(rooms[0]["pending_permissions"], 0);
    let rules = api(
        &base,
        "GET",
        &format!("/projects/{project_id}/permission-rules"),
        json!(null),
    )
    .await;
    assert!(rules.as_array().unwrap().is_empty(), "{rules}");

    // Second request: Allow always and withdraw.
    call(
        &a,
        "hub_permission_request",
        json!({"member_key": k, "tool": "Bash", "command": "cargo test"}),
    )
    .await;
    let list = api(
        &base,
        "GET",
        &format!("/rooms/{code}/permissions"),
        json!(null),
    )
    .await;
    let id2 = list.as_array().unwrap().last().unwrap()["id"]
        .as_i64()
        .unwrap();
    assert_ne!(id1, id2);
    api(
        &base,
        "POST",
        &format!("/permissions/{id2}"),
        json!({"decision": "always"}),
    )
    .await;
    let rules = api(
        &base,
        "GET",
        &format!("/projects/{project_id}/permission-rules"),
        json!(null),
    )
    .await;
    let rules = rules.as_array().unwrap();
    assert_eq!(rules.len(), 1, "{rules:?}");
    assert_eq!(rules[0]["scope"], "always");
    let rule_id = rules[0]["id"].as_i64().unwrap();

    api(
        &base,
        "DELETE",
        &format!("/permission-rules/{rule_id}"),
        json!(null),
    )
    .await;
    let rules = api(
        &base,
        "GET",
        &format!("/projects/{project_id}/permission-rules"),
        json!(null),
    )
    .await;
    assert!(rules.as_array().unwrap().is_empty(), "{rules}");
    ct.cancel();
}

#[tokio::test(flavor = "multi_thread")]
async fn user_pins_a_room_through_the_api_only() {
    let (base, ct, hub) = start().await;
    let old = plain_room(&hub, json!({"name": "old"}));
    plain_room(&hub, json!({"name": "new"}));
    let code = old["code"].as_str().unwrap();
    assert_eq!(old["pinned"], false);

    api(
        &base,
        "POST",
        &format!("/rooms/{code}/pin"),
        json!({"pinned": true}),
    )
    .await;
    let rooms = api(&base, "GET", "/rooms", json!(null)).await;
    assert_eq!(rooms[0]["code"], code, "{rooms}");
    assert_eq!(rooms[0]["pinned"], true, "{rooms}");

    // The agent doesn't have any tools.
    let a = agent(&base).await;
    let tools = a.list_all_tools().await.unwrap();
    assert!(tools.iter().all(|t| !t.name.contains("pin")), "{tools:?}");
    ct.cancel();
}

#[tokio::test(flavor = "multi_thread")]
async fn room_permission_mode_is_saved_and_checked_against_providers() {
    let (base, ct, hub) = start().await;
    let folder = tempfile::tempdir().unwrap();
    let room = api(
        &base,
        "POST",
        "/rooms",
        json!({"folder": folder.path(), "providers": [
            {"provider": "antigravity", "master": true}, {"provider": "claude"}
        ]}),
    )
    .await;
    let other = plain_room(&hub, json!({"name": "Other room"}));
    let code = room["code"].as_str().unwrap();
    let path = format!("/rooms/{code}");
    let endpoint = format!("{path}/permission-mode");
    assert_eq!(room["permission_mode"], "auto");
    assert_eq!(room["mode"], "review");

    let detail = api(&base, "GET", &path, json!(null)).await;
    assert_eq!(detail["permission_mode_limits"]["auto"], json!([]));
    let available = strix::agents::antigravity_review_configured();
    let limit = detail["permission_mode_limits"]["manual"][0].as_str();
    assert_eq!(limit.is_none(), available);
    if let Some(reason) = limit {
        assert!(reason.contains("Antigravity"));
    }
    let (status, error) = api_response(
        &base,
        "POST",
        &endpoint,
        json!({"permission_mode": "manual"}),
    )
    .await;
    assert_eq!(status, 400, "{error}");
    assert_eq!(
        api(&base, "GET", &path, json!(null)).await["room"]["permission_mode"],
        "auto"
    );
    assert!(detail["permission_mode_limits"].get("plan").is_none());
    let (status, body) =
        api_response(&base, "POST", &endpoint, json!({"permission_mode": "plan"})).await;
    assert_eq!(status, 422, "{body}");

    let reopened = api(&base, "GET", &path, json!(null)).await;
    assert_eq!(reopened["room"]["permission_mode"], "auto");
    assert_eq!(reopened["room"]["mode"], "review");
    let other_path = format!("/rooms/{}", other["code"].as_str().unwrap());
    assert_eq!(
        api(&base, "GET", &other_path, json!(null)).await["room"]["permission_mode"],
        "auto"
    );
    ct.cancel();
}

#[tokio::test(flavor = "multi_thread")]
async fn adding_a_provider_checks_the_saved_permission_mode() {
    let database = tempfile::tempdir().unwrap();
    let path = database.path().join("legacy.db");
    let (base, ct, _hub) = start_with_db(db::open(&path).unwrap()).await;
    let legacy = rusqlite::Connection::open(&path).unwrap();
    let folder = tempfile::tempdir().unwrap();
    let room = api(
        &base,
        "POST",
        "/rooms",
        json!({"folder": folder.path(), "providers": [{"provider": "claude", "master": true}]}),
    )
    .await;
    let code = room["code"].as_str().unwrap();
    let path = format!("/rooms/{code}");
    let add = format!("{path}/agents");
    let agent = |provider| json!({"provider":provider,"label_ids":[]});
    for mode in ["manual", "accept_edits"] {
        legacy
            .execute(
                "UPDATE rooms SET permission_mode = ?1 WHERE code = ?2",
                rusqlite::params![mode, code],
            )
            .unwrap();
        if strix::agents::antigravity_review_configured() {
            if mode == "manual" {
                api(&base, "POST", &add, agent("antigravity")).await;
            }
            continue;
        }
        let before = api(&base, "GET", &path, json!(null)).await["members"].clone();
        let (status, error) = api_response(&base, "POST", &add, agent("antigravity")).await;
        assert_eq!(status, 400, "{error}");
        assert!(error["error"].as_str().unwrap().contains("Choose Auto"));
        assert_eq!(
            api(&base, "GET", &path, json!(null)).await["members"],
            before
        );
    }
    api(&base, "POST", &add, agent("codex")).await;
    let resulting = api(&base, "GET", &path, json!(null)).await;
    assert_eq!(resulting["room"]["permission_mode"], "accept_edits");
    assert!(
        resulting["members"]
            .as_array()
            .unwrap()
            .iter()
            .any(|member| member["app"] == "codex")
    );
    ct.cancel();
}

#[tokio::test(flavor = "multi_thread")]
async fn full_access_api_requires_confirmation_and_restores_the_stored_mode() {
    let (base, ct, hub) = start().await;
    hub.set_owner_key(OWNER);
    let folder = tempfile::tempdir().unwrap();
    let room = hub
        .create_room("", "Grant", folder.path().to_str(), "review")
        .unwrap();
    let writer = hub
        .launch_test_agent(&room.code, strix::agents::Provider::Codex, &["Code"])
        .unwrap();
    let other = hub
        .launch_test_agent(
            &room.code,
            strix::agents::Provider::Claude,
            &["Code review"],
        )
        .unwrap();
    let path = format!("/rooms/{}", room.code);
    let endpoint = format!("{path}/permission-mode");
    let initial = api(&base, "GET", &path, json!(null)).await;
    assert_eq!(
        initial["full_access_eligible_member_ids"],
        json!([writer, other])
    );
    let (status, error) = api_response(
        &base,
        "POST",
        &endpoint,
        json!({"permission_mode": "full_access"}),
    )
    .await;
    assert_eq!(status, 400, "{error}");
    // The user token alone, without the desktop app's key, cannot enable Full access.
    let url = format!("{base}/api{endpoint}");
    let body = json!({"permission_mode": "full_access", "confirm_full_access": true});
    let without_key = tokio::task::spawn_blocking(move || {
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .build()
            .into();
        agent
            .post(&url)
            .header("Authorization", &format!("Bearer {TOKEN}"))
            .send_json(body)
            .unwrap()
            .status()
            .as_u16()
    })
    .await
    .unwrap();
    assert_eq!(without_key, 400);
    let granted = api(
        &base,
        "POST",
        &endpoint,
        json!({"permission_mode": "full_access", "confirm_full_access": true}),
    )
    .await;
    assert_eq!(granted["permission_mode"], "full_access");
    let detail = api(&base, "GET", &path, json!(null)).await;
    assert_eq!(detail["room"]["permission_mode"], "full_access");
    assert_eq!(detail["base_permission_mode"], "auto");
    assert_eq!(detail["full_access_session"], true);
    let cleared = api(&base, "DELETE", &endpoint, json!(null)).await;
    assert_eq!(cleared["permission_mode"], "auto");
    let detail = api(&base, "GET", &path, json!(null)).await;
    assert_eq!(detail["room"]["permission_mode"], "auto");
    assert_eq!(detail["full_access_session"], false);
    // With no eligible member left, Full access cannot be granted.
    hub.remove_member(writer).unwrap();
    hub.remove_member(other).unwrap();
    let (status, error) = api_response(
        &base,
        "POST",
        &endpoint,
        json!({"permission_mode": "full_access", "confirm_full_access": true}),
    )
    .await;
    assert_eq!(status, 400, "{error}");
    ct.cancel();
}

#[tokio::test(flavor = "multi_thread")]
async fn requests_without_token_or_from_browser_are_refused() {
    let (base, ct, _hub) = start().await;
    let url = format!("{base}/api/rooms");
    let codes = tokio::task::spawn_blocking(move || {
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .build()
            .into();
        let no_token = agent.get(&url).call().unwrap().status().as_u16();
        let browser = agent
            .get(&url)
            .header("Authorization", &format!("Bearer {TOKEN}"))
            .header("Origin", "https://evil.example")
            .call()
            .unwrap()
            .status()
            .as_u16();
        (no_token, browser)
    })
    .await
    .unwrap();
    assert_eq!(codes, (401, 403));
    ct.cancel();
}

/// Claude Code calls `hub_permission` (`--permission-prompt-tool`) through MCP with the header
/// `x-strix-member` in its own configuration; users approve through the API and call back `allow`.
#[tokio::test(flavor = "multi_thread")]
async fn permission_prompt_tool_reads_member_header_over_http() {
    let (base, ct, hub) = start().await;
    let dir = tempfile::tempdir().unwrap();
    let room = plain_room(
        &hub,
        json!({"name": "Permissions", "folder": dir.path().to_str().unwrap()}),
    );
    let code = room["code"].as_str().unwrap().to_string();
    let a = agent(&base).await;
    let (_, key) = member(&hub, &code, "claude_code");

    // Hub doesn't know who's asking, refuses immediately.
    let out = call(
        &a,
        "hub_permission",
        json!({"tool_name": "Bash", "input": {"command": "npx tsc"}}),
    )
    .await;
    let v: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(v["behavior"], "deny", "{out}");

    let mut headers = std::collections::HashMap::new();
    headers.insert(
        axum::http::HeaderName::from_static("x-strix-member"),
        axum::http::HeaderValue::from_str(&key).unwrap(),
    );
    let t = StreamableHttpClientTransport::from_config(
        StreamableHttpClientTransportConfig::with_uri(format!("{base}/mcp"))
            .auth_header(TOKEN)
            .custom_headers(headers),
    );
    let claude = ClientConfig::default()
        .serve(t)
        .await
        .expect("connect to MCP");
    let asking = tokio::spawn(async move {
        call(&claude, "hub_permission", json!({"tool_name": "Bash", "input": {"command": "npx tsc --noEmit"}, "tool_use_id": "t1"})).await
    });
    let mut id = None;
    for _ in 0..100 {
        let list = api(
            &base,
            "GET",
            &format!("/rooms/{code}/permissions"),
            json!(null),
        )
        .await;
        if let Some(r) = list
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["status"] == "pending")
        {
            id = r["id"].as_i64();
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    let id = id.expect("expected a permission card");
    api(
        &base,
        "POST",
        &format!("/permissions/{id}"),
        json!({"decision": "once"}),
    )
    .await;
    let out = asking.await.unwrap();
    let v: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(v["behavior"], "allow", "{out}");
    assert_eq!(v["updatedInput"]["command"], "npx tsc --noEmit");
    ct.cancel();
}

#[tokio::test(flavor = "multi_thread")]
async fn hub_tasks_requires_master_and_updates_in_labels_room() {
    let (base, ct, hub) = start().await;
    let dir = tempfile::tempdir().unwrap();

    let labels = api(&base, "GET", "/labels", json!(null)).await;
    let label_id = |name: &str| -> i64 {
        labels
            .as_array()
            .unwrap()
            .iter()
            .find(|l| l["name"] == name)
            .unwrap()["id"]
            .as_i64()
            .unwrap()
    };
    let planning_id = label_id("Planning");
    let code_id = label_id("Code");
    let design_id = label_id("Design");

    let room = api(
        &base,
        "POST",
        "/rooms",
        json!({
            "folder": dir.path().to_str().unwrap(),
            "providers": [
                { "provider": "claude", "master": true, "label_ids": [planning_id, code_id] },
                { "provider": "antigravity", "master": false, "label_ids": [design_id] }
            ]
        }),
    )
    .await;
    let code = room["code"].as_str().unwrap().to_string();

    let detail = api(&base, "GET", &format!("/rooms/{code}"), json!(null)).await;
    let members = detail["members"].as_array().unwrap();
    let claude_id = members.iter().find(|m| m["label"] == "Claude").unwrap()["id"]
        .as_i64()
        .unwrap();
    let agy_id = members
        .iter()
        .find(|m| m["label"] == "Antigravity")
        .unwrap()["id"]
        .as_i64()
        .unwrap();

    let claude = agent(&base).await;
    let agy = agent(&base).await;
    let tools = claude.list_all_tools().await.unwrap();
    assert!(tools.iter().any(|t| t.name == "hub_tasks"));
    assert!(tools.iter().any(|t| t.name == "hub_task_update"));
    assert!(tools.iter().any(|t| t.name == "hub_history"));
    assert!(tools.iter().any(|t| t.name == "hub_digest_update"));
    assert!(tools.iter().any(|t| t.name == "hub_session_handoff"));

    // The agent opened by Strix receives member_key in the turn message.
    let kc = hub.agent_job(claude_id).unwrap().unwrap().key;
    let ka = hub.agent_job(agy_id).unwrap().unwrap().key;
    let read_claude = call(&claude, "hub_read", json!({ "member_key": kc })).await;
    assert!(read_claude.contains("Claude (Master)"), "{read_claude}");
    let read_agy = call(&agy, "hub_read", json!({ "member_key": ka })).await;
    assert!(read_agy.contains("Antigravity (Member)"), "{read_agy}");

    let updated = call(
        &claude,
        "hub_digest_update",
        json!({ "member_key": kc, "decisions": "Keep the checkout flow." }),
    )
    .await;
    assert!(
        updated.contains("Room decisions updated through #"),
        "{updated}"
    );
    let (is_err, error) = call_raw(
        &agy,
        "hub_digest_update",
        json!({ "member_key": ka, "decisions": "Replace the checkout flow." }),
    )
    .await;
    assert!(
        is_err == Some(true) && error.contains("Only the Master"),
        "{error}"
    );

    let handoff = call(
        &agy,
        "hub_session_handoff",
        json!({ "member_key": ka, "text": "Continue the design." }),
    )
    .await;
    assert!(handoff.contains("Handoff saved through #"), "{handoff}");

    // Non-Master (Antigravity) is not created via hub_tasks.
    let (is_err, err_text) = call_raw(
        &agy,
        "hub_tasks",
        json!({
            "member_key": ka,
            "tasks": [{ "label": "Design", "title": "Invalid" }]
        }),
    )
    .await;
    assert_eq!(is_err, Some(true), "{err_text}");
    assert!(err_text.contains("Master"), "{err_text}");

    for missing in [
        json!({"label": "Design", "title": "Missing criteria"}),
        json!({"label": "Design", "title": "Missing criteria", "done_when": []}),
        json!({"label": "Design", "title": "Missing criteria", "done_when": ["   "]}),
    ] {
        let (is_err, error) = call_raw(
            &claude,
            "hub_tasks",
            json!({"member_key": kc, "tasks": [
                {"label": "Design", "title": "Valid sibling", "done_when": ["Ship a mockup"]},
                missing
            ]}),
        )
        .await;
        assert_eq!(is_err, Some(true));
        assert!(
            error.contains("Missing criteria") && error.contains("done_when"),
            "{error}"
        );
    }
    let plans = api(&base, "GET", &format!("/rooms/{code}/tasks"), json!(null)).await;
    assert_eq!(plans, json!([]));

    // Master (Claude) creates the job: Master by Strix opens the assignment when Master's turn is over.
    let created = call(
        &claude,
        "hub_tasks",
        json!({
            "member_key": kc,
            "tasks": [{
                "ref": "ui",
                "label": "Design",
                "title": "Design the login screen",
                "brief": "Write HTML trong .strix/canvas",
                "done_when": ["Login screen exists", "Layout fits mobile"]
            }]
        }),
    )
    .await;
    assert!(
        created.contains("#") && created.contains("(ui)"),
        "{created}"
    );

    let plans = api(&base, "GET", &format!("/rooms/{code}/tasks"), json!(null)).await;
    let task = &plans[0]["tasks"][0];
    let task_id = task["id"].as_i64().unwrap();
    assert_eq!(task["state"], "todo");
    assert_eq!(task["provider"], "Antigravity");
    assert_eq!(task["label"], "Design");

    let (is_err, error) = call_raw(
        &agy,
        "hub_task_update",
        json!({
            "member_key": ka, "task_id": task_id, "state": "done",
            "evidence": [{"criterion": 1, "detail": "Login canvas present"}]
        }),
    )
    .await;
    assert_eq!(is_err, Some(true));
    assert!(error.contains("Layout fits mobile"), "{error}");
    assert!(!error.contains("Login screen exists"), "{error}");
    let plans = api(&base, "GET", &format!("/rooms/{code}/tasks"), json!(null)).await;
    assert_eq!(plans[0]["tasks"][0]["state"], "todo");

    let updated = call(
        &agy,
        "hub_task_update",
        json!({
            "member_key": ka,
            "task_id": task_id,
            "state": "done",
            "note": "DONE design complete",
            "evidence": [
              {"criterion": 1, "detail": "Login canvas present"},
              {"criterion": 2, "detail": "Checked the 390px artboard"}
            ]
        }),
    )
    .await;
    assert!(updated.contains("done"), "{updated}");

    let plans_after = api(&base, "GET", &format!("/rooms/{code}/tasks"), json!(null)).await;
    assert_eq!(plans_after[0]["tasks"][0]["state"], "done");
    assert_eq!(plans_after[0]["tasks"][0]["note"], "DONE design complete");

    let report = call(&claude, "hub_read", json!({ "member_key": kc })).await;
    assert!(
        report.contains("Plan #") && report.contains("complete"),
        "{report}"
    );

    ct.cancel();
}

#[tokio::test]
async fn project_files_link_through_the_user_api_without_copying() {
    let folder = tempfile::tempdir().unwrap();
    std::fs::write(folder.path().join("Đăng nhập.ts"), b"file").unwrap();
    std::fs::write(folder.path().join(".env"), b"fixture").unwrap();
    let (base, stop, hub) = start().await;
    let room = hub
        .create_room("", "Project", folder.path().to_str(), "review")
        .unwrap();
    let path = format!("/rooms/{}", room.code);
    let list = api(
        &base,
        "GET",
        &format!("{path}/project-files?q=dang+nhap"),
        Value::Null,
    )
    .await;
    assert_eq!(list["entries"][0]["name"], "Đăng nhập.ts");
    let denied = api_response(
        &base,
        "POST",
        &format!("{path}/files/link"),
        json!({"path": ".env"}),
    )
    .await;
    assert_eq!(denied.0, 400);
    let file = api(
        &base,
        "POST",
        &format!("{path}/files/link"),
        json!({"path": "Đăng nhập.ts"}),
    )
    .await;
    assert_eq!(file["linked"], true);
    api(
        &base,
        "DELETE",
        &format!("{path}/files/{}", file["id"]),
        Value::Null,
    )
    .await;
    assert_eq!(
        std::fs::read(folder.path().join("Đăng nhập.ts")).unwrap(),
        b"file"
    );
    assert!(!folder.path().join(".strix/files").exists());
    stop.cancel();
}

#[tokio::test(flavor = "multi_thread")]
async fn agent_proposed_skill_stays_off_until_user_enables_it() {
    let (base, ct, hub) = start().await;
    let folder = tempfile::tempdir().unwrap();
    let room = plain_room(
        &hub,
        json!({"name": "Skill proposals", "goal": "Verify proposed skills", "folder": folder.path().to_str().unwrap()}),
    );
    let code = room["code"].as_str().unwrap().to_string();

    let a = agent(&base).await;
    let (ia, ka) = member(&hub, &code, "claude_code");
    hub.set_test_labels(ia, &["Code"]).unwrap();
    let detail = api(&base, "GET", &format!("/rooms/{code}"), json!(null)).await;
    let label = detail["members"][0]["label"].as_str().unwrap().to_string();

    // Invalid proposal (blank description) returns a tool error and writes nothing.
    let (is_err, err_text) = call_raw(
        &a,
        "hub_skill_propose",
        json!({
            "member_key": ka,
            "name": "Triage",
            "description": "   ",
            "instructions": "Ask clarifying questions first."
        }),
    )
    .await;
    assert_eq!(is_err, Some(true), "{err_text}");
    assert_eq!(api(&base, "GET", "/skills", json!(null)).await, json!([]));

    // Valid proposal saves the skill Off with proposed_by set to the member's label.
    let proposed = call(
        &a,
        "hub_skill_propose",
        json!({
            "member_key": ka,
            "name": "Triage",
            "description": "When triaging bug reports.",
            "instructions": "Ask clarifying questions first."
        }),
    )
    .await;
    assert!(proposed.contains("saved as a proposal"), "{proposed}");

    // A proposal can attach a project file as a reference document. A path outside the folder
    // is refused and writes nothing.
    std::fs::write(folder.path().join("triage.md"), "Severity levels").unwrap();
    let (is_err, refused) = call_raw(
        &a,
        "hub_skill_propose",
        json!({
            "member_key": ka, "name": "Escape", "description": "When escaping.",
            "instructions": "Read it.", "documents": ["../escape.md"]
        }),
    )
    .await;
    assert_eq!(is_err, Some(true), "{refused}");
    let with_document = call(
        &a,
        "hub_skill_propose",
        json!({
            "member_key": ka, "name": "Triage guide", "description": "When reading the guide.",
            "instructions": "Read the guide.", "documents": ["triage.md"]
        }),
    )
    .await;
    assert!(
        with_document.contains("It has 1 reference document."),
        "{with_document}"
    );
    let listed = api(&base, "GET", "/skills", json!(null)).await;
    let guide = listed
        .as_array()
        .unwrap()
        .iter()
        .find(|skill| skill["name"] == "Triage guide")
        .unwrap();
    assert_eq!(guide["document_count"], 1, "{listed}");
    assert_eq!(guide["script_count"], 0, "{listed}");
    assert_eq!(guide["enabled"], false, "{listed}");
    assert_eq!(listed.as_array().unwrap().len(), 2, "{listed}");

    let skills = api(&base, "GET", "/skills", json!(null)).await;
    let list = skills.as_array().unwrap();
    assert_eq!(list.len(), 2, "{skills}");
    let triage = list.iter().find(|s| s["name"] == "Triage").unwrap();
    let skill_id = triage["id"].as_i64().unwrap();
    assert_eq!(triage["enabled"], false);
    assert_eq!(triage["revision"], 1);
    assert_eq!(triage["proposed_by"], label);

    // While Off, hub_read does not list the skill and hub_skill refuses to load it.
    let briefing_off = call(&a, "hub_read", json!({"member_key": ka})).await;
    assert!(briefing_off.contains("No skills are on."), "{briefing_off}");
    assert!(
        !briefing_off.contains(&format!("- #{skill_id} Triage:")),
        "{briefing_off}"
    );
    let (is_err, refused) = call_raw(
        &a,
        "hub_skill",
        json!({"member_key": ka, "skill_id": skill_id}),
    )
    .await;
    assert_eq!(is_err, Some(true), "{refused}");
    assert!(refused.contains("is not available"), "{refused}");

    // Turning it on through the user API keeps proposed_by, exposes it in hub_read, and allows hub_skill.
    let enabled = api(
        &base,
        "POST",
        &format!("/skills/{skill_id}/enabled"),
        json!({"enabled": true}),
    )
    .await;
    assert_eq!(enabled["enabled"], true);
    assert_eq!(enabled["proposed_by"], label);

    let briefing_on = call(&a, "hub_read", json!({"member_key": ka})).await;
    assert!(
        briefing_on.contains(&format!("- #{skill_id} Triage: When triaging bug reports.")),
        "{briefing_on}"
    );
    let loaded = call(
        &a,
        "hub_skill",
        json!({"member_key": ka, "skill_id": skill_id}),
    )
    .await;
    assert!(
        loaded.starts_with(&format!("Skill #{skill_id}: Triage (revision 1)\n"))
            && loaded.ends_with("\n\nAsk clarifying questions first."),
        "{loaded}"
    );

    ct.cancel();
}

#[tokio::test(flavor = "multi_thread")]
async fn skill_documents_reach_an_agent_and_stay_with_their_revision() {
    let (base, ct, hub) = start().await;
    let room = plain_room(
        &hub,
        json!({"name": "Skill documents", "goal": "Verify documents", "folder": "/tmp/skill-documents"}),
    );
    let code = room["code"].as_str().unwrap().to_string();
    let a = agent(&base).await;
    let (ia, ka) = member(&hub, &code, "claude_code");
    hub.set_test_labels(ia, &["Code"]).unwrap();

    let created = api(
        &base,
        "POST",
        "/skills",
        json!({
            "name": "Release", "description": "When shipping.", "instructions": "Use the files.",
            "documents": [
                {"name": "template.md", "content": "# Release notes"},
                {"name": "history.csv", "content": "version,date\n".repeat(5_000)}
            ]
        }),
    )
    .await;
    let id = created["skill"]["id"].as_i64().unwrap();
    let template = created["skill"]["documents"][0]["id"].as_i64().unwrap();
    api(
        &base,
        "POST",
        &format!("/skills/{id}/enabled"),
        json!({"enabled": true}),
    )
    .await;

    let loaded = call(&a, "hub_skill", json!({"member_key": ka, "skill_id": id})).await;
    assert!(loaded.contains("# Release notes"), "{loaded}");
    assert!(
        loaded.contains("- history.csv (64 KB, 3 page(s)): not included"),
        "{loaded}"
    );
    // This test calls the tools outside a turn, so no revision is loaded to read from.
    let (is_err, refused) = call_raw(
        &a,
        "hub_skill_document",
        json!({"member_key": ka, "skill_id": id, "name": "history.csv", "page": 1}),
    )
    .await;
    assert_eq!(is_err, Some(true), "{refused}");
    assert!(refused.contains("with hub_skill in this turn"), "{refused}");

    let edited = api(
        &base,
        "POST",
        &format!("/skills/{id}"),
        json!({
            "name": "Release", "description": "When shipping.", "instructions": "Use the files.",
            "documents": [], "base_revision_id": created["skill"]["revision_id"]
        }),
    )
    .await;
    assert_eq!(edited["skill"]["revision"], 2);
    let loaded = call(&a, "hub_skill", json!({"member_key": ka, "skill_id": id})).await;
    assert!(loaded.ends_with("\n\nUse the files."), "{loaded}");
    let kept = api(
        &base,
        "GET",
        &format!("/skills/{id}/revisions/1/documents/{template}"),
        json!(null),
    )
    .await;
    assert_eq!(kept["content"], "# Release notes");
    ct.cancel();
}

/// The Hub's token estimate: four ASCII characters or one other character per token.
fn estimated_tokens(text: &str) -> usize {
    let ascii = text.chars().filter(char::is_ascii).count();
    ascii.div_ceil(4) + text.chars().count() - ascii
}

#[tokio::test(flavor = "multi_thread")]
async fn a_turn_reads_document_pages_from_the_revision_it_loaded() {
    let (base, ct, hub) = start().await;
    let room = plain_room(
        &hub,
        json!({"name": "Paged documents", "goal": "Verify paging", "folder": "/tmp/skill-pages"}),
    );
    let code = room["code"].as_str().unwrap().to_string();
    let a = agent(&base).await;
    let (ia, ka) = member(&hub, &code, "claude_code");
    hub.set_test_labels(ia, &["Code"]).unwrap();

    let mut history = String::from("Ghi chú phát hành\n");
    for row in 0..2_300 {
        history.push_str(&format!("row {row:05},release note line\n"));
    }
    let created = api(
        &base,
        "POST",
        "/skills",
        json!({
            "name": "Release", "description": "When shipping.", "instructions": "Use the files.",
            "documents": [
                {"name": "notes.md", "content": "# Release notes\nShip on Fridays."},
                {"name": "history.csv", "content": history}
            ]
        }),
    )
    .await;
    let id = created["skill"]["id"].as_i64().unwrap();
    let notes = created["skill"]["documents"][0]["id"].as_i64().unwrap();
    let paged = created["skill"]["documents"][1]["id"].as_i64().unwrap();
    api(
        &base,
        "POST",
        &format!("/skills/{id}/enabled"),
        json!({"enabled": true}),
    )
    .await;

    hub.open_test_turn(ia).unwrap();
    let loaded = call(&a, "hub_skill", json!({"member_key": ka, "skill_id": id})).await;
    assert!(
        loaded.starts_with(&format!("Skill #{id}: Release (revision 1)\n")),
        "{loaded}"
    );
    assert!(loaded.contains("- notes.md: included below\n"), "{loaded}");
    assert!(
        loaded.contains("\n--- Start of notes.md ---\n# Release notes\nShip on Fridays.\n"),
        "{loaded}"
    );
    assert!(
        loaded.contains("- history.csv (") && loaded.contains(", 3 page(s)): not included"),
        "{loaded}"
    );
    assert!(!loaded.contains("row 00000"), "{loaded}");

    // The user saves a new revision without documents and turns the skill off during the turn.
    let edited = api(
        &base,
        "POST",
        &format!("/skills/{id}"),
        json!({
            "name": "Release", "description": "When shipping.", "instructions": "Changed.",
            "documents": [], "base_revision_id": created["skill"]["revision_id"]
        }),
    )
    .await;
    assert_eq!(edited["skill"]["revision"], 2);
    api(
        &base,
        "POST",
        &format!("/skills/{id}/enabled"),
        json!({"enabled": false}),
    )
    .await;

    let mut joined = String::new();
    for page in 1..=3 {
        let text = call(
            &a,
            "hub_skill_document",
            json!({"member_key": ka, "skill_id": id, "name": "History.CSV", "page": page}),
        )
        .await;
        assert!(estimated_tokens(&text) <= 8_000, "page {page} is too long");
        let (head, body) = text.split_once("\n\n").unwrap();
        let next = if page < 3 {
            format!(" Continue with page {}.", page + 1)
        } else {
            String::new()
        };
        assert_eq!(
            head,
            format!("history.csv from skill #{id}, page {page} of 3.{next}")
        );
        joined.push_str(body);
    }
    assert_eq!(joined, history);
    let (is_err, refused) = call_raw(
        &a,
        "hub_skill_document",
        json!({"member_key": ka, "skill_id": id, "name": "history.csv", "page": 4}),
    )
    .await;
    assert_eq!(is_err, Some(true), "{refused}");
    assert!(
        refused.contains("Page must be between 1 and 3."),
        "{refused}"
    );

    let reply = hub.finish_test_turn(ia, "Shipped.").unwrap().unwrap();
    let log = api(
        &base,
        "GET",
        &format!("/rooms/{code}/messages"),
        json!(null),
    )
    .await;
    let message = log
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["id"] == reply)
        .unwrap();
    assert_eq!(message["body"], "Shipped.");
    assert_eq!(
        message["skills"],
        json!([{"skill_id": id, "revision": 1, "name": "Release", "documents": ["notes.md", "history.csv"]}])
    );

    // Revision 1 stays readable with both documents after the edit and the switch-off.
    let old = api(
        &base,
        "GET",
        &format!("/skills/{id}/revisions/1"),
        json!(null),
    )
    .await;
    assert_eq!(old["revision"], 1);
    assert_eq!(old["enabled"], false);
    assert_eq!(old["instructions"], "Use the files.");
    assert_eq!(old["documents"].as_array().unwrap().len(), 2);
    let kept = api(
        &base,
        "GET",
        &format!("/skills/{id}/revisions/1/documents/{paged}"),
        json!(null),
    )
    .await;
    assert_eq!(kept["content"], history);
    // A document id from revision 1 does not belong to revision 2.
    let (status, _) = api_response(
        &base,
        "GET",
        &format!("/skills/{id}/revisions/2/documents/{notes}"),
        json!(null),
    )
    .await;
    assert_eq!(status, 404);
    ct.cancel();
}
