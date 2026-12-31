//! A user connects a local stdio MCP server, and agents use its tools through the real Hub.
//! Stand-in scripts replace the provider CLIs, so this needs no codegraph and no provider account.
//!
//! This test binary plays four parts. The one test that runs by default starts `scenario` in a
//! child process with a temporary home. The Hub in that process launches `fake_provider` as
//! `claude` or `agy`, and `fake_mcp_server` as the MCP server.
#![cfg(unix)]
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::too_many_lines,
    clippy::disallowed_methods,
    clippy::print_stdout,
    reason = "a test may panic, lock directly, run one long scenario and speak a stdio protocol"
)]

use std::{
    any::Any,
    collections::HashMap,
    env, fs,
    io::{Read, Write},
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{Arc, Mutex},
    time::Duration,
};

use keyring::credential::{Credential, CredentialApi, CredentialBuilderApi};
use rmcp::{
    ServiceExt,
    model::{CallToolRequestParams, ClientConfig},
    transport::{
        StreamableHttpClientTransport, streamable_http_client::StreamableHttpClientTransportConfig,
    },
};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

const OWNER: &str = "desktop_owner_key";
const ROOT: &str = "STRIX_E2E_ROOT";
const SERVER_LOG: &str = "MCP_E2E_LOG";
/// Marks the temporary folder of a run. The MCP server writes its log only next to it.
const RUN_MARKER: &str = "strix-mcp-e2e-run";
/// Ten seconds before an approval card stops waiting.
const NEAR_CARD_EXPIRY: Duration = Duration::from_secs(4 * 60 + 50);
/// Past the five minutes an approval card waits.
const AFTER_CARD_EXPIRY: Duration = Duration::from_secs(5 * 60 + 1);
const EXPIRED: &str = "The approval expired. Request the action again if it is still needed.";
const BLOCKED: &str = "The user blocked this MCP tool.";
const NEEDS_MARK: &str =
    "This turn cannot write, and the user has not marked this MCP tool as read-only.";

#[test]
fn agents_use_mcp_tools_only_as_the_user_allows() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    for dir in [
        "bin", "home", "data", "project", "runtime", "steps", "results",
    ] {
        fs::create_dir(root.join(dir)).unwrap();
    }
    fs::write(root.join(RUN_MARKER), "").unwrap();
    let exe = env::current_exe().unwrap();
    stand_in(
        &root,
        "claude",
        &format!(
            r#"case "$*" in
  *"auth status"*) echo '{{"loggedIn":true,"authMethod":"claude.ai","apiProvider":"firstParty","subscriptionType":"pro"}}'; exit 0 ;;
esac
{}"#,
            run_fake_provider(&exe, "claude")
        ),
    );
    stand_in(&root, "agy", &run_fake_provider(&exe, "agy"));
    // No room has a Codex member. The script keeps a real `codex` from ever being found.
    stand_in(
        &root,
        "codex",
        &format!("echo codex >> \"${ROOT}/unexpected\"\nexit 1"),
    );

    // The child gets no variable of the user's session: no home, no keyring bus, no CLI settings.
    let home = root.join("home");
    let output = Command::new(&exe)
        .args(["--exact", "scenario", "--ignored", "--nocapture"])
        .env_clear()
        .env(ROOT, &root)
        .env("HOME", &home)
        .env("XDG_DATA_HOME", home.join(".local/share"))
        .env("XDG_CONFIG_HOME", home.join(".config"))
        .env("XDG_CACHE_HOME", home.join(".cache"))
        .env("XDG_STATE_HOME", home.join(".local/state"))
        .env("XDG_RUNTIME_DIR", root.join("runtime"))
        .env("DBUS_SESSION_BUS_ADDRESS", "unix:path=/nonexistent")
        .env(
            "PATH",
            format!("{}:/usr/bin:/bin", root.join("bin").display()),
        )
        .env("STRIX_HOME", root.join("data"))
        .env("STRIX_ISOLATED", "1")
        .env("STRIX_CLAUDE_CMD", root.join("bin/claude"))
        .env("STRIX_AGY_CMD", root.join("bin/agy"))
        .env("STRIX_CODEX_CMD", root.join("bin/codex"))
        .env("STRIX_GH", "/bin/false")
        .env("STRIX_MEM_MIN_FREE_PCT", "off")
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(
        output.status.success() && root.join("passed").exists(),
        "The scenario failed ({}):\n{}\n{}",
        output.status,
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );
}

fn stand_in(root: &Path, name: &str, body: &str) {
    let path = root.join("bin").join(name);
    fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
}

/// Shell lines that keep the CLI arguments in a file and run `fake_provider`.
fn run_fake_provider(exe: &Path, provider: &str) -> String {
    format!(
        "args=\"${ROOT}/{provider}-args.$$\"\nprintf '%s\\0' \"$@\" > \"$args\"\nFAKE_PROVIDER={provider} FAKE_ARGS=\"$args\" exec '{}' --exact fake_provider --ignored --nocapture --quiet",
        exe.display()
    )
}

// ------------------------------------------------------------------------ the scenario

#[tokio::test]
#[ignore = "runs in the child process of agents_use_mcp_tools_only_as_the_user_allows"]
async fn scenario() {
    let Some(root) = env::var_os(ROOT).map(PathBuf::from) else {
        return;
    };
    assert_isolated(&root);
    // Installed before the Hub starts, so no secret reaches the user's keyring.
    let secrets = Entries::default();
    keyring::set_default_credential_builder(Box::new(MemoryKeyring(secrets.clone())));

    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let ct = CancellationToken::new();
    let hub = tokio::spawn(strix::serve_with_owner(
        root.join("data"),
        port,
        ct.clone(),
        Some(OWNER.into()),
    ));
    let api = Api::connect(&root, port).await;

    let writer_room = create_room(&api, &root, &[("claude", "Code")]).await;
    let reader_room = create_room(
        &api,
        &root,
        &[("antigravity", "Planning"), ("claude", "Code review")],
    )
    .await;
    let server_log = root.join("server.log");
    connect_server(&api, &server_log, writer_room.project).await;
    assert!(
        secrets
            .lock()
            .unwrap()
            .contains_key("Strix MCP/mcp-mac-key"),
        "The Hub did not use the in-memory keyring"
    );

    writer_turn(&api, &root, &writer_room.code, &server_log).await;
    read_only_turn(&api, &root, &reader_room.code, &server_log).await;
    // Each tool ran exactly as often as the user let it.
    assert_eq!(
        executions(&server_log),
        ["lookup writer", "write_note first", "lookup reader"]
    );
    assert!(!root.join("unexpected").exists(), "Codex was launched");

    let (servers, helpers): (Vec<_>, Vec<_>) = started(&server_log).into_iter().unzip();
    assert!(
        servers.iter().any(|pid| alive(*pid)),
        "No server process was left for the Hub to stop: {servers:?}"
    );
    ct.cancel();
    tokio::time::timeout(Duration::from_secs(30), hub)
        .await
        .expect("The Hub did not stop")
        .unwrap()
        .unwrap();
    // The app exits as soon as `serve` returns, so the servers must be gone by now, not later.
    let left: Vec<_> = servers.into_iter().filter(|pid| alive(*pid)).collect();
    assert!(
        left.is_empty(),
        "Server processes outlived the Hub: {left:?}"
    );
    // A killed grandchild stays listed until its new parent reaps it.
    eventually("every helper process to end", async || {
        helpers.iter().all(|pid| !alive(*pid)).then_some(())
    })
    .await;
    fs::write(root.join("passed"), "").unwrap();
}

/// Stop before the Hub starts when anything could reach the user's own state.
fn assert_isolated(root: &Path) {
    let inside = |name: &str| {
        let value = env::var_os(name).unwrap_or_else(|| panic!("{name} is not set"));
        assert!(Path::new(&value).starts_with(root), "{name}={value:?}");
    };
    for name in [
        "HOME",
        "XDG_DATA_HOME",
        "XDG_CONFIG_HOME",
        "STRIX_HOME",
        // `find_cli` takes these before it looks at PATH or `~/.local/bin`.
        "STRIX_CLAUDE_CMD",
        "STRIX_AGY_CMD",
        "STRIX_CODEX_CMD",
    ] {
        inside(name);
    }
    assert_eq!(env::var("STRIX_ISOLATED").as_deref(), Ok("1"));
}

struct Room {
    code: String,
    project: i64,
}

/// A room like the desktop app creates it. The first provider is the Master.
async fn create_room(api: &Api, root: &Path, team: &[(&str, &str)]) -> Room {
    let labels = api.get("/labels").await;
    let providers: Vec<Value> = team
        .iter()
        .map(|(provider, label)| {
            let id = labels
                .as_array()
                .unwrap()
                .iter()
                .find(|l| l["name"] == *label)
                .unwrap_or_else(|| panic!("No label {label} in {labels}"))["id"]
                .clone();
            json!({"provider": provider, "label_ids": [id]})
        })
        .collect();
    let room = api
        .post(
            "/rooms",
            json!({"folder": root.join("project"), "providers": providers}),
        )
        .await;
    Room {
        code: room["code"].as_str().unwrap().to_owned(),
        project: room["project_id"].as_i64().unwrap(),
    }
}

/// Add, enable and test the server as Connections does, then set a policy per tool.
async fn connect_server(api: &Api, server_log: &Path, project: i64) {
    let created = api
        .post(
            "/mcp-servers",
            json!({
                "name": "fake",
                "command": env::current_exe().unwrap(),
                "args": ["--exact", "fake_mcp_server", "--ignored", "--nocapture", "--quiet"],
                "shared": false,
                "env": {SERVER_LOG: server_log},
            }),
        )
        .await;
    let path = format!("/mcp-servers/{}", created["id"]);
    api.post(&format!("{path}/enabled"), json!({"enabled": true}))
        .await;
    api.post(&format!("{path}/test"), json!({"project": project}))
        .await;
    let server = api.get("/mcp-servers").await[0].clone();
    for (tool, policy, read_only) in [
        ("lookup", "allow", true),
        ("write_note", "ask", false),
        ("wipe", "block", false),
    ] {
        api.post(
            &format!("{path}/policy"),
            json!({
                "revision": server["revision"],
                "tool": tool,
                "fingerprint": server["tool_fingerprints"][tool],
                "policy": policy,
                "read_only": read_only,
            }),
        )
        .await;
    }
}

/// The user asks Claude directly. The chat turn starts read-only and asks for write access, so
/// the Hub runs the request again as a write turn. That turn lists the tools, then calls a blocked
/// tool, an allowed one, and three times a tool that asks: allow once, deny, and no answer.
async fn writer_turn(api: &Api, root: &Path, code: &str, server_log: &Path) {
    let note = |text: &str| call("write_note", text);
    write_read_first_steps(
        root,
        "claude",
        code,
        &[
            note("early"),
            json!({"tool": "hub_request_write", "args": {"reason": "Save the notes"}}),
        ],
    );
    write_steps(
        root,
        "claude",
        code,
        &[
            json!({"tool": "hub_mcp_tools", "args": {}}),
            json!({"tool": "hub_mcp_tools", "args": {"server": "fake", "tool": "wipe"}}),
            call("wipe", "writer"),
            call("lookup", "writer"),
            note("first"),
            note("second"),
            note("third"),
        ],
    );
    api.post(
        &format!("/rooms/{code}/messages"),
        json!({"text": "@Claude use the fake server"}),
    )
    .await;

    let first = pending_card(api, code, 1).await;
    assert!(
        first["command"]
            .as_str()
            .unwrap()
            .starts_with("fake: write_note\n"),
        "{first}"
    );
    assert_eq!(
        executions(server_log),
        ["lookup writer"],
        "A tool that asks ran before the user answered"
    );
    // Answered just inside the five minutes, the same call still runs.
    advance(NEAR_CARD_EXPIRY).await;
    assert_eq!(cards(api, code).await[0]["status"], "pending");
    decide(api, &first, "once").await;

    // Allow once covered one call: the next one asks again.
    let second = pending_card(api, code, 2).await;
    assert_eq!(
        executions(server_log),
        ["lookup writer", "write_note first"]
    );
    decide(api, &second, "deny").await;

    let third = pending_card(api, code, 3).await;
    expire(api, code, &third["id"]).await;

    check_read_first_results(&results(api, root, "claude.read", code).await);
    check_writer_results(&results(api, root, "claude", code).await);
    // One card per call that asked. Allow and Block open none.
    assert_eq!(cards(api, code).await.len(), 3);
    reply_with(api, code, "answer for writer").await;
}

/// The read turn cannot call a tool that writes, and is told how to get write access.
fn check_read_first_results(turn: &Value) {
    assert_args(turn, "--tools", "Read,Grep,Glob");
    let calls = turn["calls"].as_array().unwrap();
    assert!(
        err(&calls[0]).starts_with(NEEDS_MARK) && err(&calls[0]).contains("hub_request_write"),
        "{}",
        calls[0]
    );
    assert!(
        ok(&calls[1]).contains("Write access requested"),
        "{}",
        calls[1]
    );
}

/// What each call of `writer_turn` returned to the agent, in the order it made them.
fn check_writer_results(turn: &Value) {
    assert_args(turn, "--permission-mode", "acceptEdits");
    let calls = turn["calls"].as_array().unwrap();
    let overview = ok(&calls[0]);
    assert!(
        overview.contains("- lookup") && overview.contains("- write_note"),
        "{overview}"
    );
    assert!(!overview.contains("wipe"), "A blocked tool is listed");
    assert_eq!(err(&calls[1]), "This MCP server or tool is not available.");
    assert_eq!(err(&calls[2]), BLOCKED);
    assert!(ok(&calls[3]).contains("answer for writer"), "{}", calls[3]);
    assert!(ok(&calls[4]).contains("saved first"), "{}", calls[4]);
    assert_eq!(err(&calls[5]), "The user denied this permission.");
    assert_eq!(err(&calls[6]), EXPIRED);
}

/// The Master assigns a review task. A reviewer's task turn cannot write, so only the tool the
/// user marked read-only answers.
async fn read_only_turn(api: &Api, root: &Path, code: &str, server_log: &Path) {
    let task = json!({
        "label": "Code review",
        "provider": "claude",
        "title": "Check the fake server",
        "done_when": ["The lookup result is reported"],
    });
    write_steps(
        root,
        "agy",
        code,
        &[json!({"tool": "hub_tasks", "args": {"tasks": [task]}})],
    );
    write_steps(
        root,
        "claude",
        code,
        &[
            json!({"tool": "hub_mcp_tools", "args": {}}),
            call("lookup", "reader"),
            call("write_note", "reader"),
            call("wipe", "reader"),
        ],
    );
    api.post(
        &format!("/rooms/{code}/messages"),
        json!({"text": "@Antigravity get the fake server reviewed"}),
    )
    .await;

    let master = results(api, root, "agy", code).await;
    ok(&master["calls"][0]);
    let turn = results(api, root, "claude", code).await;
    assert_args(&turn, "--tools", "Read,Grep,Glob");
    let calls = turn["calls"].as_array().unwrap();
    let overview = ok(&calls[0]);
    assert!(overview.contains("- lookup"), "{overview}");
    assert!(
        !overview.contains("write_note") && !overview.contains("wipe"),
        "{overview}"
    );
    assert!(ok(&calls[1]).contains("answer for reader"), "{}", calls[1]);
    assert_eq!(err(&calls[2]), NEEDS_MARK);
    assert_eq!(err(&calls[3]), BLOCKED);
    assert!(cards(api, code).await.is_empty());
    reply_with(api, code, "answer for reader").await;
    assert_eq!(executions(server_log).len(), 3);
}

fn call(tool: &str, text: &str) -> Value {
    json!({"tool": "hub_mcp_call", "args": {"server": "fake", "tool": tool, "arguments": {"text": text}}})
}

/// What the next read-only turn of `provider` in this room does.
fn write_read_first_steps(root: &Path, provider: &str, code: &str, steps: &[Value]) {
    write_steps(root, &format!("{provider}.read"), code, steps);
}

/// What the next turn of `provider` in this room does.
fn write_steps(root: &Path, provider: &str, code: &str, steps: &[Value]) {
    fs::write(
        root.join(format!("steps/{provider}-{code}.json")),
        serde_json::to_vec(steps).unwrap(),
    )
    .unwrap();
}

async fn results(api: &Api, root: &Path, provider: &str, code: &str) -> Value {
    let path = root.join(format!("results/{provider}-{code}.json"));
    for _ in 0..1500 {
        if let Ok(body) = fs::read(&path) {
            return serde_json::from_slice(&body).unwrap();
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let messages = api.get(&format!("/rooms/{code}/messages")).await;
    panic!("No result from {provider} in room {code}. Messages: {messages}");
}

fn ok(call: &Value) -> &str {
    assert_eq!(call["is_error"], false, "{call}");
    call["text"].as_str().unwrap()
}

fn err(call: &Value) -> &str {
    assert_eq!(call["is_error"], true, "{call}");
    call["text"].as_str().unwrap()
}

fn assert_args(turn: &Value, flag: &str, value: &str) {
    let args = turn["args"].as_array().unwrap();
    assert!(
        args.windows(2).any(|w| w[0] == flag && w[1] == value),
        "No {flag} {value} in {args:?}"
    );
}

async fn cards(api: &Api, code: &str) -> Vec<Value> {
    api.get(&format!("/rooms/{code}/permissions"))
        .await
        .as_array()
        .unwrap()
        .clone()
}

/// Wait for card number `count` of the room to wait for the user.
async fn pending_card(api: &Api, code: &str, count: usize) -> Value {
    eventually(&format!("approval card {count}"), async || {
        let cards = cards(api, code).await;
        (cards.len() == count && cards[count - 1]["status"] == "pending")
            .then(|| cards[count - 1].clone())
    })
    .await
}

async fn decide(api: &Api, card: &Value, decision: &str) {
    api.post(
        &format!("/permissions/{}", card["id"]),
        json!({"decision": decision}),
    )
    .await;
}

/// Move the Tokio clock, which the card's wait and the Hub's other timers follow.
async fn advance(by: Duration) {
    tokio::time::pause();
    tokio::time::advance(by).await;
    tokio::time::resume();
}

/// Let the card's wait run out on the Tokio clock instead of waiting five minutes. The clock is
/// advanced once, so a longer wait fails here.
async fn expire(api: &Api, code: &str, id: &Value) {
    // The card can be visible a moment before its timer starts. A timer that starts after the
    // advance does not fire, so a slow start can only fail the test.
    tokio::time::sleep(Duration::from_millis(500)).await;
    advance(AFTER_CARD_EXPIRY).await;
    // A short window of real time: a longer wait would otherwise run out while this polls.
    let expired = eventually("the card to expire", async || {
        cards(api, code)
            .await
            .iter()
            .any(|card| card["id"] == *id && card["status"] == "expired")
            .then_some(())
    });
    tokio::time::timeout(Duration::from_secs(10), expired)
        .await
        .unwrap_or_else(|_| panic!("Card {id} did not expire after {AFTER_CARD_EXPIRY:?}"));
}

/// The turn's final answer, which carries the tool result, reaches the room.
async fn reply_with(api: &Api, code: &str, text: &str) {
    eventually(&format!("a reply with {text:?}"), async || {
        api.get(&format!("/rooms/{code}/messages"))
            .await
            .as_array()
            .unwrap()
            .iter()
            .any(|m| m["body"].as_str().is_some_and(|body| body.contains(text)))
            .then_some(())
    })
    .await;
}

async fn eventually<T>(what: &str, mut check: impl AsyncFnMut() -> Option<T>) -> T {
    for _ in 0..1500 {
        if let Some(value) = check().await {
            return value;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("Timed out waiting for {what}");
}

/// The calls the MCP server ran, as "tool text", in order.
fn executions(server_log: &Path) -> Vec<String> {
    fs::read_to_string(server_log)
        .unwrap_or_default()
        .lines()
        .filter_map(|line| line.strip_prefix("call ").map(String::from))
        .collect()
}

/// Every server process that started, with the helper it started.
fn started(server_log: &Path) -> Vec<(libc::pid_t, libc::pid_t)> {
    fs::read_to_string(server_log)
        .unwrap()
        .lines()
        .filter_map(|line| line.strip_prefix("start "))
        .map(|pids| {
            let (server, helper) = pids.split_once(' ').unwrap();
            (server.parse().unwrap(), helper.parse().unwrap())
        })
        .collect()
}

fn alive(pid: libc::pid_t) -> bool {
    // SAFETY: Signal 0 only checks whether the process exists.
    unsafe { libc::kill(pid, 0) == 0 }
}

/// The desktop app's side of the HTTP API.
struct Api {
    base: String,
    token: String,
}

impl Api {
    async fn connect(root: &Path, port: u16) -> Self {
        let base = format!("http://127.0.0.1:{port}/api");
        let token = eventually("the Hub to listen", async || {
            std::net::TcpStream::connect(("127.0.0.1", port)).ok()?;
            fs::read_to_string(root.join("data/token")).ok()
        })
        .await;
        Self { base, token }
    }

    async fn get(&self, path: &str) -> Value {
        self.send(path, None).await
    }

    async fn post(&self, path: &str, body: Value) -> Value {
        self.send(path, Some(body)).await
    }

    async fn send(&self, path: &str, body: Option<Value>) -> Value {
        let url = format!("{}{path}", self.base);
        let auth = format!("Bearer {}", self.token);
        let (status, value) = tokio::task::spawn_blocking(move || {
            let agent: ureq::Agent = ureq::Agent::config_builder()
                .http_status_as_error(false)
                .timeout_global(Some(Duration::from_secs(60)))
                .build()
                .into();
            let mut response = match body {
                Some(body) => agent
                    .post(&url)
                    .header("Authorization", &auth)
                    .header("X-Strix-Owner", OWNER)
                    .send_json(body),
                None => agent
                    .get(&url)
                    .header("Authorization", &auth)
                    .header("X-Strix-Owner", OWNER)
                    .call(),
            }
            .unwrap();
            let status = response.status().as_u16();
            let value: Value = response.body_mut().read_json().unwrap_or_default();
            (status, value)
        })
        .await
        .unwrap();
        assert_eq!(status, 200, "{path}: {value}");
        value
    }
}

// ------------------------------------------------------------------------ the keyring

type Entries = Arc<Mutex<HashMap<String, Vec<u8>>>>;

/// The keyring crate's own mock forgets a secret with its entry, and the Hub opens a new entry for
/// each read.
struct MemoryKeyring(Entries);

struct MemoryEntry {
    entries: Entries,
    key: String,
}

impl CredentialBuilderApi for MemoryKeyring {
    fn build(
        &self,
        _target: Option<&str>,
        service: &str,
        user: &str,
    ) -> keyring::Result<Box<Credential>> {
        Ok(Box::new(MemoryEntry {
            entries: self.0.clone(),
            key: format!("{service}/{user}"),
        }))
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}

impl CredentialApi for MemoryEntry {
    fn set_secret(&self, secret: &[u8]) -> keyring::Result<()> {
        self.entries
            .lock()
            .unwrap()
            .insert(self.key.clone(), secret.to_vec());
        Ok(())
    }

    fn get_secret(&self) -> keyring::Result<Vec<u8>> {
        self.entries
            .lock()
            .unwrap()
            .get(&self.key)
            .cloned()
            .ok_or(keyring::Error::NoEntry)
    }

    fn delete_credential(&self) -> keyring::Result<()> {
        self.entries
            .lock()
            .unwrap()
            .remove(&self.key)
            .map(|_| ())
            .ok_or(keyring::Error::NoEntry)
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}

// ------------------------------------------------------------------------ the provider CLI

/// Stands in for one `claude` or `agy` turn: runs the room's steps over the Hub's MCP endpoint.
#[tokio::test]
#[ignore = "provider stand-in"]
async fn fake_provider() {
    let Ok(provider) = env::var("FAKE_PROVIDER") else {
        return;
    };
    let root = PathBuf::from(env::var_os(ROOT).unwrap());
    let args: Vec<String> = fs::read_to_string(env::var_os("FAKE_ARGS").unwrap())
        .unwrap()
        .split_terminator('\0')
        .map(String::from)
        .collect();
    let after = |flag: &str| &args[args.iter().position(|a| a == flag).unwrap() + 1];
    // `claude` reads the prompt on stdin and gets its MCP configuration as a file. `agy` takes the
    // prompt as an argument; its configuration is shared, which an isolated Hub does not write.
    let (prompt, config) = if provider == "claude" {
        let mut prompt = String::new();
        std::io::stdin().read_to_string(&mut prompt).unwrap();
        (prompt, PathBuf::from(after("--mcp-config")))
    } else {
        (after("-p").clone(), root.join("data/claude-mcp.json"))
    };
    let word_after = |marker: &str| -> String {
        let start = prompt.find(marker).unwrap() + marker.len();
        prompt[start..]
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
            .collect()
    };
    let room = word_after("in Strix room ");
    // A read-only turn takes its own step list, if the room has one.
    let read_only = prompt.contains("call hub_request_write")
        && root
            .join(format!("steps/{provider}.read-{room}.json"))
            .exists();
    let name = if read_only {
        format!("{provider}.read-{room}")
    } else {
        format!("{provider}-{room}")
    };

    // Each step list is taken once. A turn without one only replies.
    let taken = root.join(format!("steps/{name}.taken"));
    let mut reply = String::from("ok");
    if fs::rename(root.join(format!("steps/{name}.json")), &taken).is_ok() {
        let steps: Vec<Value> = serde_json::from_slice(&fs::read(&taken).unwrap()).unwrap();
        let calls = run_steps(&config, &word_after("member_key is "), steps).await;
        for call in &calls {
            if call["is_error"] == false {
                reply.push('\n');
                reply.push_str(call["text"].as_str().unwrap());
            }
        }
        let partial = root.join(format!("results/{name}.partial"));
        fs::write(
            &partial,
            serde_json::to_vec(&json!({"args": args, "calls": calls})).unwrap(),
        )
        .unwrap();
        fs::rename(partial, root.join(format!("results/{name}.json"))).unwrap();
    }
    let result = if provider == "claude" {
        json!({"type": "result", "is_error": false, "result": reply})
    } else {
        json!({"event": "result", "result": {"conversation_id": "fake", "status": "SUCCESS", "response": reply}})
    };
    println!("\n{result}");
}

async fn run_steps(config: &Path, member_key: &str, steps: Vec<Value>) -> Vec<Value> {
    let config: Value = serde_json::from_slice(&fs::read(config).unwrap()).unwrap();
    let strix = &config["mcpServers"]["strix"];
    let token = strix["headers"]["Authorization"]
        .as_str()
        .and_then(|value| value.strip_prefix("Bearer "))
        .unwrap();
    let transport = StreamableHttpClientTransport::from_config(
        StreamableHttpClientTransportConfig::with_uri(strix["url"].as_str().unwrap())
            .auth_header(token),
    );
    let client = ClientConfig::default().serve(transport).await.unwrap();
    let mut calls = Vec::new();
    for step in steps {
        let mut args = step["args"].as_object().unwrap().clone();
        args.insert("member_key".into(), json!(member_key));
        let tool = step["tool"].as_str().unwrap().to_owned();
        let result = client
            .call_tool(CallToolRequestParams::new(tool).with_arguments(args))
            .await
            .unwrap();
        let text: Vec<&str> = result
            .content
            .iter()
            .filter_map(|c| c.as_text().map(|t| t.text.as_str()))
            .collect();
        calls.push(json!({"is_error": result.is_error == Some(true), "text": text.join("\n")}));
    }
    client.cancel().await.unwrap();
    calls
}

// ------------------------------------------------------------------------ the MCP server

/// A stdio MCP server that records each process it starts and each tool it runs.
#[test]
#[ignore = "stdio fixture"]
fn fake_mcp_server() {
    let Some(log) = env::var_os(SERVER_LOG).map(PathBuf::from) else {
        return;
    };
    // A variable that is already set in the shell must not make `--ignored` write to its path.
    if !log
        .parent()
        .is_some_and(|dir| dir.join(RUN_MARKER).exists())
    {
        return;
    }
    let record = |line: String| {
        let mut file = fs::OpenOptions::new()
            .append(true)
            .create(true)
            .open(&log)
            .unwrap();
        writeln!(file, "{line}").unwrap();
    };
    // Real servers can start helpers of their own. The Hub has to end those too.
    let mut helper = Command::new("sleep")
        .arg("120")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    record(format!("start {} {}", std::process::id(), helper.id()));
    let send = |id: &Value, result: Value| {
        println!("{}", json!({"jsonrpc": "2.0", "id": id, "result": result}));
    };
    for line in std::io::stdin().lines() {
        let message: Value = serde_json::from_str(&line.unwrap()).unwrap();
        let id = &message["id"];
        match message["method"].as_str() {
            Some("initialize") => send(
                id,
                json!({
                    "protocolVersion": message["params"]["protocolVersion"],
                    "capabilities": {"tools": {}},
                    "serverInfo": {"name": "fake", "version": "1"},
                }),
            ),
            Some("tools/list") => {
                let tools: Vec<Value> = ["lookup", "write_note", "wipe"]
                    .iter()
                    .map(|name| json!({"name": name, "inputSchema": {"type": "object"}}))
                    .collect();
                send(id, json!({"tools": tools}));
            }
            Some("tools/call") => {
                let tool = message["params"]["name"].as_str().unwrap();
                let text = message["params"]["arguments"]["text"].as_str().unwrap();
                record(format!("call {tool} {text}"));
                let answer = if tool == "lookup" {
                    format!("answer for {text}")
                } else {
                    format!("saved {text}")
                };
                send(id, json!({"content": [{"type": "text", "text": answer}]}));
            }
            _ => {}
        }
    }
    // Stay after stdin closes, so only the Hub ending the process tree removes this server.
    helper.wait().unwrap();
}
