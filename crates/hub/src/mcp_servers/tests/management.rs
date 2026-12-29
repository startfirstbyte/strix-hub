use super::{Arc, Hub, VALUE, client::fixture, setup};
use crate::mcp_servers::fingerprint;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

struct Api {
    hub: Arc<Hub>,
    url: String,
}
impl Api {
    async fn new(desktop: bool) -> Self {
        let hub = Arc::new(if desktop {
            setup().0
        } else {
            Hub::new(crate::db::open_in_memory().unwrap())
        });
        if desktop {
            hub.set_owner_key("owner");
        }
        let app = crate::transport::app_with_agent_token(
            hub.clone(),
            "user",
            "agent",
            CancellationToken::new(),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/api/mcp-servers", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        Self { hub, url }
    }
    /// The same Hub and client, for another collection under `/api`.
    fn resource(&self, name: &str) -> Self {
        Self {
            hub: self.hub.clone(),
            url: self.url.replace("/mcp-servers", &format!("/{name}")),
        }
    }
    fn request(&self, path: &str, body: Option<Value>, key: Option<&str>, expected: u16) -> Value {
        self.send("Bearer user", path, body, key, expected)
    }
    fn send(
        &self,
        auth: &str,
        path: &str,
        body: Option<Value>,
        key: Option<&str>,
        expected: u16,
    ) -> Value {
        let url = format!("{}{path}", self.url);
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .build()
            .into();
        let mut result = tokio::task::block_in_place(|| match body {
            Some(body) => {
                let req = agent.post(&url).header("Authorization", auth);
                let req = if let Some(key) = key {
                    req.header("X-Strix-Owner", key)
                } else {
                    req
                };
                req.send_json(body)
            }
            None if path.is_empty() => agent.get(&url).header("Authorization", auth).call(),
            None => {
                let req = agent.delete(&url).header("Authorization", auth);
                let req = if let Some(key) = key {
                    req.header("X-Strix-Owner", key)
                } else {
                    req
                };
                req.call()
            }
        })
        .unwrap();
        let status = result.status().as_u16();
        let text = result.body_mut().read_to_string().unwrap();
        assert!(!text.contains(VALUE));
        assert_eq!(status, expected, "{text}");
        if expected == 401 {
            return Value::Null;
        }
        serde_json::from_str(&text).unwrap()
    }
    fn list(&self) -> Value {
        self.request("", None, None, 200)
    }
    fn post(&self, path: &str, body: Value) -> Value {
        self.request(path, Some(body), Some("owner"), 200)
    }
}
fn draft() -> Value {
    let d = fixture(false);
    json!({"name":d.name,"command":d.command,"args":d.args,"env":d.env,"shared":false})
}

#[tokio::test(flavor = "multi_thread")]
async fn desktop_manages_servers_without_returning_secrets() {
    let api = Api::new(true).await;
    let created = api.post("", draft());
    assert_eq!(created["env_names"], json!(["TOKEN"]));
    assert_eq!(api.list()[0]["name"], "blender");
    let mut edited = draft();
    edited["name"] = json!("renamed");
    edited["env"]["TOKEN"] = Value::Null;
    api.post("/1", edited);
    assert_eq!(api.list()[0]["name"], "renamed");
    api.post("/1/enabled", json!({"enabled":true}));
    let rows = api.list();
    assert_eq!(rows[0]["enabled"], true);
    assert_eq!(rows[0]["env_names"], json!(["TOKEN"]));
    assert_eq!(rows[0]["trust"], "trusted");
    api.post("/1/confirm", json!({"digest":rows[0]["digest"]}));
    api.hub
        .conn()
        .execute("UPDATE mcp_servers SET args='[1]'", [])
        .unwrap();
    assert_eq!(api.list()[0]["trust"], "invalid");
    api.request("/1", None, Some("owner"), 200);
    assert_eq!(api.list(), json!([]));
}

#[tokio::test(flavor = "multi_thread")]
async fn user_without_owner_and_agent_cannot_manage_servers() {
    let api = Api::new(true).await;
    api.post("", draft());
    let before = api.list();
    for path in [
        "",
        "/1",
        "/1/enabled",
        "/1/test",
        "/1/confirm",
        "/1/policy",
        "/1/error-output",
    ] {
        api.request(path, Some(draft()), None, 403);
        api.request(path, Some(draft()), Some("wrong"), 403);
        api.send("Bearer agent", path, Some(draft()), Some("owner"), 401);
    }
    api.request("/1", None, None, 403);
    api.send("Bearer agent", "/1", None, Some("owner"), 401);
    assert_eq!(api.list(), before);
}

#[tokio::test(flavor = "multi_thread")]
async fn proposals_are_listed_like_servers_and_only_the_desktop_dismisses_them() {
    let api = Api::new(true).await;
    api.hub
        .conn()
        .execute(
            "INSERT INTO mcp_proposals(name,command,args,env_names,shared,reason,proposed_by)
             VALUES('playwright','npx','[\"-y\"]','[\"API_TOKEN\"]',0,'Why.','Claude')",
            [],
        )
        .unwrap();
    let proposals = api.resource("mcp-server-proposals");
    let listed = proposals.list();
    let created = listed[0]["created_at"].clone();
    assert!(created.is_i64(), "{listed}");
    assert_eq!(
        listed,
        json!([{"id":1,"name":"playwright","command":"npx","args":["-y"],"env_names":["API_TOKEN"],
            "shared":false,"reason":"Why.","proposed_by":"Claude","created_at":created}])
    );

    proposals.send("Bearer agent", "", None, None, 401);
    let denied = proposals.request("/1", None, None, 403);
    assert!(denied["error"].as_str().unwrap().contains("desktop app"));
    proposals.request("/1", None, Some("wrong"), 403);
    proposals.send("Bearer agent", "/1", None, Some("owner"), 401);
    assert_eq!(proposals.list(), listed);

    let missing = proposals.request("/99", None, Some("owner"), 404);
    assert_eq!(missing["error"], "MCP server proposal 99 not found");
    proposals.request("/1", None, Some("owner"), 200);
    assert_eq!(proposals.list(), json!([]));
    assert_eq!(api.list(), json!([]), "dismissing creates no server");
}

#[tokio::test(flavor = "multi_thread")]
async fn standalone_lists_and_explains_desktop_requirement() {
    let api = Api::new(false).await;
    let denied = api.request("", Some(draft()), Some("owner"), 403);
    assert!(denied["error"].as_str().unwrap().contains("desktop app"));
    assert_eq!(api.list(), json!([]));
}

#[tokio::test(flavor = "multi_thread")]
async fn test_only_stops_its_own_process_and_policy_requires_current_tool() {
    let api = Api::new(true).await;
    let a = tempfile::tempdir().unwrap();
    let b = tempfile::tempdir().unwrap();
    let project = |p: &std::path::Path| {
        api.hub
            .create_room("", "test", p.to_str(), "review")
            .unwrap()
            .project_id
            .unwrap()
    };
    let (first, second) = (project(a.path()), project(b.path()));
    api.post("", draft());
    let server = api.post("/1/enabled", json!({"enabled":true}));
    api.request("/1/test", Some(json!({"project":-1})), Some("owner"), 404);
    api.hub.mcp_tools(1, a.path()).await.unwrap();
    for id in [first, second] {
        api.post("/1/test", json!({"project":id}));
    }
    let list = api.list();
    let statuses = list[0]["status"].as_array().unwrap();
    assert_eq!(statuses.len(), 2);
    for (dir, state) in [(&a, "connected"), (&b, "stopped")] {
        assert!(statuses.iter().any(|s| {
            s["folder"]
                == dir
                    .path()
                    .canonicalize()
                    .unwrap()
                    .to_string_lossy()
                    .as_ref()
                && s["state"] == state
        }));
    }
    let mut choice = json!({"tool":"echo","revision":server["revision"],"fingerprint":list[0]["tool_fingerprints"]["echo"],"policy":"allow","read_only":true});
    let saved = api.post("/1/policy", choice.clone());
    assert_eq!(
        saved["policies"]["echo"]["fingerprint"]
            .as_str()
            .unwrap()
            .len(),
        64
    );
    choice["tool"] = json!("missing");
    api.request("/1/policy", Some(choice.clone()), Some("owner"), 400);
    choice["tool"] = json!("echo");
    api.post("/1/enabled", json!({"enabled":false}));
    api.request("/1/policy", Some(choice), Some("owner"), 400);
    assert_eq!(api.list()[0]["status"], json!([]));
}
#[test]
fn nested_key_order_does_not_change_approval() {
    let a = json!({"name":"x","inputSchema":{"properties":{"x":1,"y":2}}});
    let mut b = json!({"inputSchema":{"properties":{"y":2,"x":1}},"name":"x"});
    assert_eq!(fingerprint(&a).unwrap(), fingerprint(&b).unwrap());
    b["description"] = json!("changed");
    assert_ne!(fingerprint(&a).unwrap(), fingerprint(&b).unwrap());
}

#[tokio::test(flavor = "multi_thread")]
async fn policy_requires_the_definition_seen_before_refresh() {
    let api = Api::new(true).await;
    let revision = api.post("", draft())["revision"].as_i64().unwrap();
    let refresh = |description: &str| {
        let tool = json!({"name":"echo","description":description,"inputSchema":{"type":"object"}});
        api.hub
            .save_tool_list(1, revision, std::slice::from_ref(&tool))
            .unwrap();
        let list = api.list();
        assert_eq!(list[0]["tools"][0], tool);
        list[0]["tool_fingerprints"]["echo"].clone()
    };
    let first = refresh("first");
    let second = refresh("second");
    assert_ne!(first, second);
    let mut body = json!({"tool":"echo","revision":revision,"policy":"allow","read_only":true,"fingerprint":first});
    let rejected = api.request("/1/policy", Some(body.clone()), Some("owner"), 400);
    assert_eq!(
        rejected["error"],
        "MCP server changed. Reload and try again."
    );
    assert_eq!(api.list()[0]["policies"], json!({}));
    body["fingerprint"] = second.clone();
    let saved = api.post("/1/policy", body);
    assert_eq!(saved["policies"]["echo"]["fingerprint"], second);
}

#[tokio::test(flavor = "multi_thread")]
async fn policy_of_a_duplicated_tool_name_applies_to_its_first_definition() {
    let api = Api::new(true).await;
    let revision = api.post("", draft())["revision"].as_i64().unwrap();
    let tool = |description: &str| json!({"name":"echo","description":description,"inputSchema":{"type":"object"}});
    api.hub
        .save_tool_list(1, revision, &[tool("first"), tool("second")])
        .unwrap();
    let listed = api.list()[0]["tool_fingerprints"]["echo"].clone();
    let body = json!({"tool":"echo","revision":revision,"policy":"allow","read_only":true,"fingerprint":listed});
    let saved = api.post("/1/policy", body);
    assert_eq!(saved["policies"]["echo"]["fingerprint"], listed);
}

#[tokio::test(flavor = "multi_thread")]
async fn test_distinguishes_disabled_and_missing_command() {
    let api = Api::new(true).await;
    let folder = tempfile::tempdir().unwrap();
    let project = api
        .hub
        .create_room("", "probe", folder.path().to_str(), "review")
        .unwrap()
        .project_id
        .unwrap();
    let mut server = draft();
    server["command"] = json!("strix-no-such-mcp-test-command");
    api.post("", server);
    let probe = || {
        api.request(
            "/1/test",
            Some(json!({"project":project})),
            Some("owner"),
            400,
        )
    };
    assert_eq!(probe()["error"], "MCP server disabled");
    api.post("/1/enabled", json!({"enabled":true}));
    let failed = probe();
    assert_eq!(failed["error"], "MCP command not found on PATH");
    assert_eq!(api.list()[0]["status"][0]["last_error"], failed["error"]);
    let output = api.post("/1/error-output", json!({}));
    assert_eq!(output[0]["output"], Value::Null, "nothing ran");
}

#[tokio::test(flavor = "multi_thread")]
async fn only_the_error_output_route_returns_stderr_with_secrets_masked() {
    let api = Api::new(true).await;
    let dir = tempfile::tempdir().unwrap();
    api.post("", draft());
    api.post("/1/enabled", json!({"enabled":true}));
    api.hub.mcp_tools(1, dir.path()).await.unwrap();
    assert_eq!(api.post("/1/error-output", json!({})), json!([]));

    let params = rmcp::model::CallToolRequestParams::new("diagnostic");
    let call = api
        .hub
        .mcp_call(1, dir.path(), params, CancellationToken::new());
    call.await.unwrap_err();

    // `request` also asserts that no response holds the secret value.
    let failed = api.post("/1/error-output", json!({}));
    let output = failed[0]["output"].as_str().unwrap();
    assert!(output.ends_with("[redacted]END"), "{output}");
    let listed = &api.list()[0]["status"][0];
    assert_eq!(listed["folder"], failed[0]["folder"]);
    // The Hub may see the closed pipe before the exit, so only the kind's shape is fixed.
    let kind = listed["last_error"].as_str().unwrap();
    assert!(kind.starts_with("MCP ") && !kind.contains(':'), "{kind}");
    assert!(!api.list().to_string().contains("[redacted]END"));
}

#[tokio::test(flavor = "multi_thread")]
async fn missing_server_returns_not_found() {
    let api = Api::new(true).await;
    api.post("", draft());
    for (path, body) in [
        ("/999", None),
        ("/999", Some(draft())),
        ("/999/enabled", Some(json!({"enabled":true}))),
        ("/999/confirm", Some(json!({"digest":"x"}))),
        (
            "/999/policy",
            Some(
                json!({"tool":"echo","revision":1,"fingerprint":"x","policy":"allow","read_only":false}),
            ),
        ),
    ] {
        let error = api.request(path, body, Some("owner"), 404);
        assert_eq!(error["error"], "MCP server 999 not found");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn malformed_environment_never_echoes_values() {
    let api = Api::new(true).await;
    let mut body = draft();
    body["env"]["TOKEN"] = json!(9876543210_u64);
    let rejected = api.request("", Some(body), Some("owner"), 400);
    assert_eq!(rejected, json!({"error":"Invalid MCP server request"}));
    assert_eq!(api.list(), json!([]));
}
