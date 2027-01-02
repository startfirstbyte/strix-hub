use super::{
    Arc, Draft, Hub, Policy, ToolPolicy, client::enable, client::fixture, client::marker,
    fingerprint, setup,
};
use crate::agents::{Provider, TurnAccess};
use crate::permissions::{DenialCapture, PermissionRequestView};
use anyhow::Result;
use rmcp::model::CallToolRequestParams;
use serde_json::{Map, Value, json};
use std::{fs, time::Duration};
use tokio::{
    task::JoinHandle,
    time::{sleep, timeout},
};
use tokio_util::sync::CancellationToken;

/// A room with a project folder, one enabled fake server and a writer in a running turn.
pub(crate) struct Session {
    pub(crate) hub: Arc<Hub>,
    pub(crate) server: i64,
    pub(crate) member: i64,
    pub(crate) key: String,
    pub(crate) room: String,
    room_id: i64,
    pub(crate) folder: tempfile::TempDir,
}

impl Session {
    fn new() -> Self {
        Self::with(|_| {})
    }

    fn with(prepare: impl FnOnce(&mut Hub)) -> Self {
        Self::serving(fixture(false), prepare)
    }

    pub(crate) fn serving(server: Draft, prepare: impl FnOnce(&mut Hub)) -> Self {
        let (mut hub, _) = setup();
        prepare(&mut hub);
        let server = enable(&hub, server);
        let folder = tempfile::tempdir().unwrap();
        let room = hub
            .create_room("", "Work", folder.path().to_str(), "review")
            .unwrap();
        let (room, room_id) = (room.code, room.id);
        let member = hub
            .launch_test_agent(&room, Provider::Claude, &["Code"])
            .unwrap();
        let key = hub
            .conn()
            .query_row(
                "SELECT session_key FROM members WHERE id=?",
                [member],
                |r| r.get(0),
            )
            .unwrap();
        let session = Self {
            hub: Arc::new(hub),
            server,
            member,
            key,
            room,
            room_id,
            folder,
        };
        session.start_turn();
        session
    }

    fn start_turn(&self) {
        for tokens in [&self.hub.agent_runs, &self.hub.turn_exits] {
            tokens
                .lock()
                .unwrap()
                .insert(self.member, CancellationToken::new());
        }
        self.hub.open_test_turn(self.member).unwrap();
        self.set_access(TurnAccess::Write);
    }

    pub(crate) fn set_access(&self, access: TurnAccess) {
        let mut turns = self.hub.active_turns.lock().unwrap();
        let turn = turns.get_mut(&self.member).unwrap();
        turn.access = Some(access);
        turn.exec_task_id = None;
    }

    /// The fingerprint of `echo` as the fixture lists it, leaving no process behind.
    async fn live_fingerprint(&self) -> String {
        fingerprint(&self.live_tool().await).unwrap()
    }

    async fn live_tool(&self) -> Value {
        let tools = self
            .hub
            .mcp_tools(self.server, self.folder.path())
            .await
            .unwrap();
        self.hub.mcp_clients.stop(self.server).await;
        tools[0].clone()
    }

    fn rule(&self, policy: Policy, read_only: bool, fingerprint: &str) {
        let revision = self.hub.launch_definition(self.server).unwrap();
        let rule = ToolPolicy {
            policy,
            read_only,
            fingerprint: fingerprint.to_owned(),
        };
        self.hub
            .set_tool_policy(self.server, revision.server.revision, "echo", &rule)
            .unwrap();
    }

    fn saved_rule(&self) -> Option<ToolPolicy> {
        let launch = self.hub.launch_definition(self.server).unwrap();
        launch.server.policies.get("echo").cloned()
    }

    fn call(&self, tool: &str, arguments: Value) -> JoinHandle<Result<Value>> {
        let (hub, key, tool) = (self.hub.clone(), self.key.clone(), tool.to_owned());
        let arguments: Map<String, Value> = arguments.as_object().unwrap().clone();
        tokio::spawn(async move { hub.mcp_gated_call(&key, "blender", &tool, arguments).await })
    }

    fn echo(&self) -> JoinHandle<Result<Value>> {
        self.call("echo", json!({"text": "hi"}))
    }

    pub(crate) fn cards(&self) -> Vec<PermissionRequestView> {
        self.hub.permission_requests(&self.room).unwrap()
    }

    pub(crate) async fn card(&self) -> PermissionRequestView {
        timeout(Duration::from_secs(10), async {
            loop {
                if let Some(card) = self
                    .cards()
                    .into_iter()
                    .find(|card| card.status == "pending" && card.in_turn)
                {
                    return card;
                }
                sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("no approval card")
    }

    pub(crate) fn decide(&self, card: &PermissionRequestView, decision: &str) -> Result<()> {
        self.hub
            .decide_permission(card.id, decision, None, None)
            .map(drop)
    }

    /// Names of the `tools/call` requests that reached the server.
    pub(crate) fn sent(&self) -> Vec<String> {
        fs::read_to_string(self.folder.path().join("sent"))
            .unwrap_or_default()
            .lines()
            .map(str::to_owned)
            .collect()
    }

    async fn started(&self) -> bool {
        !self.hub.mcp_clients.status(self.server).await.is_empty()
    }

    async fn stop(&self) {
        self.hub.mcp_clients.stop_all().await;
    }
}

async fn error_of(call: JoinHandle<Result<Value>>) -> String {
    timeout(Duration::from_secs(20), call)
        .await
        .expect("the call did not end")
        .unwrap()
        .expect_err("the call succeeded")
        .to_string()
}

async fn result_of(call: JoinHandle<Result<Value>>) -> Value {
    timeout(Duration::from_secs(20), call)
        .await
        .expect("the call did not end")
        .unwrap()
        .unwrap()
}

#[tokio::test]
async fn mcp_unknown_tool_asks() {
    let s = Session::new();
    let call = s.call("echo", json!({"zeta": 1, "alpha": {"b": 2, "a": 3}}));
    let card = s.card().await;
    assert_eq!(card.tool_name, "McpTool");
    let (first, arguments) = card.command.split_once('\n').unwrap();
    assert_eq!(first, "blender: echo");
    assert_eq!(
        serde_json::from_str::<Value>(arguments).unwrap(),
        json!({"zeta": 1, "alpha": {"b": 2, "a": 3}})
    );
    assert!(arguments.find("alpha").unwrap() < arguments.find("zeta").unwrap());
    assert!(card.reason.as_deref().unwrap().contains("outside"));
    assert!(s.sent().is_empty());
    s.decide(&card, "once").unwrap();
    result_of(call).await;
    assert_eq!(s.sent(), ["echo"]);
    s.stop().await;
}

#[tokio::test]
async fn mcp_allowed_tool_runs_without_a_card() {
    let s = Session::new();
    let fingerprint = s.live_fingerprint().await;
    s.rule(Policy::Allow, false, &fingerprint);
    let capture = DenialCapture::start();
    result_of(s.echo()).await;
    assert!(s.cards().is_empty());
    assert_eq!(s.sent(), ["echo"]);
    let log = capture.text();
    let line = log
        .lines()
        .find(|line| line.contains("Sending an MCP tool call"))
        .expect("the call was not logged");
    assert!(
        line.contains("approved=false") && !line.contains("hi"),
        "{line}"
    );
    s.stop().await;
}

#[tokio::test]
async fn mcp_blocked_tool_starts_nothing() {
    let s = Session::new();
    s.rule(Policy::Block, false, "any");
    let capture = DenialCapture::start();
    let error = error_of(s.call("echo", json!({"text": "private-208"}))).await;
    assert!(error.contains("blocked"), "{error}");
    capture.check("policy", "McpTool", Some((s.member, s.room_id)), None, None);
    assert!(s.cards().is_empty());
    assert!(!s.started().await);
}

#[tokio::test]
async fn mcp_read_turn_needs_mark() {
    let s = Session::new();
    let fingerprint = s.live_fingerprint().await;
    s.rule(Policy::Allow, false, &fingerprint);
    s.set_access(TurnAccess::Read);
    let error = error_of(s.echo()).await;
    assert!(error.contains("read-only"), "{error}");
    assert!(s.cards().is_empty());
    assert!(!s.started().await);
    assert!(s.sent().is_empty());
}

#[tokio::test]
async fn mcp_read_turn_marked_tool_asks() {
    let s = Session::new();
    let fingerprint = s.live_fingerprint().await;
    s.rule(Policy::Ask, true, &fingerprint);
    s.set_access(TurnAccess::Read);
    let call = s.echo();
    let card = s.card().await;
    s.decide(&card, "deny").unwrap();
    error_of(call).await;
    assert!(s.sent().is_empty());
    s.stop().await;
}

#[tokio::test]
async fn mcp_read_turn_card_can_be_approved() {
    let s = Session::new();
    let fingerprint = s.live_fingerprint().await;
    s.rule(Policy::Ask, true, &fingerprint);
    s.set_access(TurnAccess::Read);
    let call = s.echo();
    let card = s.card().await;
    s.decide(&card, "once").unwrap();
    result_of(call).await;
    assert_eq!(s.sent(), ["echo"]);
    s.stop().await;
}

#[tokio::test]
async fn mcp_allow_once_runs_once() {
    let s = Session::new();
    let call = s.echo();
    let first = s.card().await;
    assert!(s.decide(&first, "always").is_err());
    s.decide(&first, "once").unwrap();
    result_of(call).await;
    assert!(s.saved_rule().is_none());

    let again = s.echo();
    let second = s.card().await;
    assert_ne!(first.id, second.id);
    s.decide(&second, "deny").unwrap();
    error_of(again).await;
    assert_eq!(s.sent(), ["echo"]);
    s.stop().await;
}

#[tokio::test]
async fn mcp_deny_and_expiry_do_not_call() {
    let s = Session::new();
    let call = s.echo();
    let card = s.card().await;
    s.hub
        .decide_permission(card.id, "deny", None, Some("not this file"))
        .unwrap();
    let error = error_of(call).await;
    assert!(error.contains("not this file"), "{error}");
    s.stop().await;

    let s = Session::with(|hub| hub.mcp_clients.test_card_wait(50));
    error_of(s.echo()).await;
    let card = s.cards().pop().unwrap();
    assert_eq!(card.status, "expired");
    assert!(s.decide(&card, "once").is_err());
    assert!(s.sent().is_empty());
    s.stop().await;
}

#[tokio::test]
async fn mcp_turn_end_expires_card() {
    type End = fn(&Session);
    let ends: [(&str, End); 3] = [
        ("stopped, failed or timed out", |s| {
            s.hub.agent_runs.lock().unwrap()[&s.member].cancel();
        }),
        ("ended", |s| {
            s.hub.turn_exits.lock().unwrap()[&s.member].cancel();
        }),
        ("member removed", |s| {
            s.hub.remove_member(s.member).unwrap();
        }),
    ];
    for (name, end) in ends {
        let s = Session::new();
        let call = s.echo();
        let card = s.card().await;
        end(&s);
        let error = error_of(call).await;
        assert!(error.contains("Turn "), "{name}: {error}");
        assert_eq!(s.cards().pop().unwrap().status, "expired", "{name}");
        assert!(s.decide(&card, "once").is_err(), "{name}");
        assert!(s.sent().is_empty(), "{name}");
        s.stop().await;
    }

    let s = Session::new();
    let call = s.echo();
    let card = s.card().await;
    let hub = s.hub.clone();
    let room = s.room.clone();
    let deletion = tokio::spawn(async move { hub.delete_room(&room).await });
    error_of(call).await;
    assert!(s.decide(&card, "once").is_err());
    deletion.abort();
    assert!(s.sent().is_empty());
    s.stop().await;
}

#[tokio::test]
async fn mcp_late_approval_after_restart() {
    let s = Session::new();
    let call = s.echo();
    let card = s.card().await;
    s.hub.agent_runs.lock().unwrap()[&s.member].cancel();
    s.start_turn();
    // The decision can still be recorded before the old call wakes. It must not run.
    drop(s.decide(&card, "once"));
    let error = error_of(call).await;
    assert!(error.contains("Turn cancelled"), "{error}");
    assert!(s.sent().is_empty());
    s.stop().await;
}

#[tokio::test]
async fn mcp_restart_expires_card() {
    let s = Session::new();
    let call = s.echo();
    let card = s.card().await;
    // What the Hub does at startup to the cards of turns that no longer exist.
    s.hub.expire_provider_approvals(None).unwrap();
    assert!(s.decide(&card, "once").is_err());
    assert!(s.sent().is_empty());
    call.abort();
    s.stop().await;
}

/// Open a card, let `change` happen, then allow the card. Nothing may reach the server.
async fn refused_after(change: impl FnOnce(&Session), prepare: impl FnOnce(&Session)) -> String {
    let s = Session::new();
    prepare(&s);
    let call = s.echo();
    let card = s.card().await;
    change(&s);
    s.decide(&card, "once").unwrap();
    let error = error_of(call).await;
    assert!(s.sent().is_empty(), "{error}");
    s.stop().await;
    error
}

#[tokio::test]
async fn mcp_recheck_after_approval() {
    let none = |_: &Session| {};
    let error = refused_after(|s| s.set_access(TurnAccess::Read), none).await;
    assert!(error.contains("changed"), "{error}");

    let labels = |s: &Session| {
        s.hub
            .active_turns
            .lock()
            .unwrap()
            .get_mut(&s.member)
            .unwrap()
            .access = None;
    };
    let error = refused_after(
        |s| {
            s.hub
                .conn()
                .execute("DELETE FROM member_labels WHERE member_id=?", [s.member])
                .unwrap();
        },
        labels,
    )
    .await;
    assert!(error.contains("changed"), "{error}");

    let capture = DenialCapture::start();
    let error = refused_after(|s| s.rule(Policy::Block, false, "any"), none).await;
    assert!(error.contains("changed"), "{error}");
    let log = capture.text();
    assert!(
        log.contains("Refused an MCP tool call before sending it"),
        "{log}"
    );
    drop(capture);

    let disabled = |s: &Session| {
        s.hub.set_enabled(s.server, false).unwrap();
    };
    refused_after(disabled, none).await;

    let edited = |s: &Session| {
        let draft = Draft {
            args: [fixture(false).args, vec!["--color=never".into()]].concat(),
            ..fixture(false)
        };
        s.hub.update_mcp_server(s.server, draft).unwrap();
    };
    let error = refused_after(edited, none).await;
    // Refused before the edited definition is started.
    assert!(error.contains("MCP server changed"), "{error}");

    refused_after(|s| s.hub.delete_mcp_server(s.server).unwrap(), none).await;

    let full_access = |s: &Session| {
        s.hub.grant_full_access(&s.room).unwrap();
        let cancel = s.hub.agent_runs.lock().unwrap()[&s.member].clone();
        s.hub.hold_test_full_access(s.room_id, s.member, cancel);
    };
    let error = refused_after(|s| s.hub.revoke_room_full_access(s.room_id), full_access).await;
    // Revoking also cancels the turn that held the grant.
    assert!(error.contains("Turn cancelled"), "{error}");
}

#[tokio::test]
async fn mcp_changed_definition_asks() {
    let s = Session::new();
    s.rule(Policy::Allow, true, "stale");
    let call = s.echo();
    let card = s.card().await;
    let rule = s.saved_rule().unwrap();
    assert_eq!(rule.policy, Policy::Ask);
    assert!(!rule.read_only);
    s.decide(&card, "deny").unwrap();
    error_of(call).await;

    // A definition that changes under a running server is seen too.
    let fingerprint = rule.fingerprint;
    s.rule(Policy::Allow, false, &fingerprint);
    s.redefine().await;
    let call = s.echo();
    let card = s.card().await;
    s.decide(&card, "deny").unwrap();
    error_of(call).await;

    s.rule(Policy::Block, true, "stale");
    let error = error_of(s.echo()).await;
    assert!(error.contains("blocked"), "{error}");
    assert_eq!(s.saved_rule().unwrap().policy, Policy::Block);
    assert_eq!(s.sent(), ["redefine"]);
    s.stop().await;
}

#[tokio::test]
async fn mcp_changed_input_schema_asks() {
    let s = Session::new();
    let mut approved = s.live_tool().await;
    approved["inputSchema"] = json!({"type": "object", "required": ["text"]});
    s.rule(Policy::Allow, false, &fingerprint(&approved).unwrap());
    let call = s.echo();
    let card = s.card().await;
    assert_eq!(s.saved_rule().unwrap().policy, Policy::Ask);
    s.decide(&card, "deny").unwrap();
    error_of(call).await;
    assert!(s.sent().is_empty());
    s.stop().await;
}

#[tokio::test]
async fn mcp_definition_changed_while_the_card_waits() {
    let s = Session::new();
    let call = s.echo();
    let card = s.card().await;
    s.redefine().await;
    s.decide(&card, "once").unwrap();
    let error = error_of(call).await;
    assert!(error.contains("changed"), "{error}");
    assert_eq!(s.sent(), ["redefine"]);
    s.stop().await;
}

impl Session {
    /// End the server's process, as an exit or the idle limit does.
    async fn stop_process(&self) {
        self.hub.mcp_clients.stop(self.server).await;
    }

    /// Call a fixture tool directly, outside the gate.
    async fn tell(&self, tool: &'static str) {
        self.hub
            .mcp_call(
                self.server,
                self.folder.path(),
                CallToolRequestParams::new(tool),
                CancellationToken::new(),
            )
            .await
            .unwrap();
    }

    /// Make the running server change the description of `echo`.
    async fn redefine(&self) {
        self.hub
            .mcp_call(
                self.server,
                self.folder.path(),
                CallToolRequestParams::new("redefine"),
                CancellationToken::new(),
            )
            .await
            .unwrap();
        timeout(Duration::from_secs(10), async {
            loop {
                let tools = self
                    .hub
                    .mcp_tools(self.server, self.folder.path())
                    .await
                    .unwrap();
                if tools[0]["description"] == "changed" {
                    break;
                }
                sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
    }
}

#[tokio::test]
async fn mcp_changed_tool_rejects_read_turn() {
    let s = Session::new();
    s.rule(Policy::Allow, true, "stale");
    s.set_access(TurnAccess::Read);
    let error = error_of(s.echo()).await;
    assert!(error.contains("read-only"), "{error}");
    assert!(s.cards().is_empty());
    assert!(!s.saved_rule().unwrap().read_only);
    assert!(s.sent().is_empty());
    s.stop().await;
}

#[tokio::test]
async fn mcp_duplicate_waiting_refused() {
    let s = Session::new();
    let call = s.echo();
    let card = s.card().await;
    let error = error_of(s.echo()).await;
    assert!(error.contains("already waiting"), "{error}");
    assert_eq!(s.cards().len(), 1);
    s.decide(&card, "deny").unwrap();
    error_of(call).await;
    assert!(s.sent().is_empty());
    s.stop().await;
}

#[tokio::test]
async fn mcp_tampered_definition_not_started() {
    let s = Session::new();
    s.hub
        .conn()
        .execute("UPDATE mcp_servers SET command='other'", [])
        .unwrap();
    error_of(s.echo()).await;
    assert!(s.cards().is_empty());
    assert!(!s.started().await);
}

#[tokio::test]
async fn mcp_card_is_not_marked_dangerous() {
    let s = Session::new();
    let call = s.call("echo", json!({"code": "rm -rf /"}));
    let card = s.card().await;
    assert!(!card.dangerous);
    s.decide(&card, "once").unwrap();
    result_of(call).await;
    s.stop().await;
}

#[tokio::test]
async fn mcp_event_has_no_arguments() {
    let s = Session::new();
    // Codex cards wait for a delivery receipt, which a call the Hub runs never gets.
    s.hub
        .conn()
        .execute("UPDATE members SET app='codex' WHERE id=?", [s.member])
        .unwrap();
    let call = s.call("echo", json!({"text": "private-208"}));
    let card = s.card().await;
    s.decide(&card, "once").unwrap();
    result_of(call).await;
    assert!(s.cards().pop().unwrap().delivery.is_none());
    let events: Vec<String> = {
        let conn = s.hub.conn();
        let mut query = conn
            .prepare("SELECT body FROM messages WHERE kind='event'")
            .unwrap();
        let rows = query.query_map([], |r| r.get(0)).unwrap();
        rows.map(rusqlite::Result::unwrap).collect()
    };
    assert!(events.iter().any(|body| body.contains("blender: echo")));
    assert!(!events.iter().any(|body| body.contains("private-208")));
    s.stop().await;
}

#[tokio::test]
async fn mcp_card_opens_in_full_access() {
    let s = Session::new();
    s.hub.grant_full_access(&s.room).unwrap();
    s.start_turn();
    let call = s.echo();
    let card = s.card().await;
    s.decide(&card, "once").unwrap();
    result_of(call).await;
    s.stop().await;
}

#[tokio::test]
async fn mcp_oversize_arguments_are_refused() {
    let s = Session::new();
    let text = "x".repeat(crate::permissions::MAX_INPUT_JSON_BYTES);
    let error = error_of(s.call("echo", json!({"text": text}))).await;
    assert!(error.contains("cannot be reviewed"), "{error}");
    assert!(s.cards().is_empty());
    assert!(s.sent().is_empty());
    s.stop().await;
}

#[tokio::test]
async fn mcp_edit_before_dispatch() {
    let s = Session::new();
    let revision = s.hub.launch_definition(s.server).unwrap().server.revision;
    s.hub.set_enabled(s.server, false).unwrap();
    s.hub.set_enabled(s.server, true).unwrap();
    let error = s
        .hub
        .mcp_call_approved(
            (s.server, revision),
            "any",
            s.folder.path(),
            CallToolRequestParams::new("echo"),
            CancellationToken::new(),
        )
        .await
        .unwrap_err()
        .to_string();
    assert!(error.contains("changed"), "{error}");
    assert!(s.sent().is_empty());
    s.stop().await;
}

#[tokio::test]
async fn mcp_missing_tool_is_error() {
    let s = Session::new();
    let error = error_of(s.call("absent", json!({}))).await;
    assert!(error.contains("Unknown MCP tool"), "{error}");
    let error = error_of(s.call("echo\nforged", json!({}))).await;
    assert!(error.contains("Invalid"), "{error}");
    assert!(s.cards().is_empty());
    assert!(s.sent().is_empty());
    s.stop().await;
}

#[tokio::test]
async fn mcp_room_without_folder_is_refused() {
    let s = Session::new();
    s.hub
        .conn()
        .execute("UPDATE members SET folder=NULL", [])
        .unwrap();
    let error = error_of(s.echo()).await;
    assert!(error.contains("no project folder"), "{error}");
    assert!(!s.started().await);
}

#[tokio::test]
async fn mcp_tool_list_is_filtered() {
    let s = Session::new();
    enable(
        &s.hub,
        Draft {
            name: "missing".into(),
            command: "no-such-strix-mcp-command".into(),
            ..fixture(false)
        },
    );
    let listed = s.hub.mcp_gated_tools(&s.key, None).await.unwrap();
    assert_eq!(listed[0].server, "blender");
    assert_eq!(listed[0].tools.as_ref().unwrap()[0]["name"], "echo");
    assert_eq!(listed[1].server, "missing");
    let error = listed[1].tools.as_ref().unwrap_err();
    assert!(!error.contains('\n'), "{error}");

    s.set_access(TurnAccess::Read);
    assert!(
        s.hub
            .mcp_gated_tools(&s.key, None)
            .await
            .unwrap()
            .is_empty()
    );
    let fingerprint = s.live_fingerprint().await;
    s.rule(Policy::Ask, true, &fingerprint);
    let listed = s.hub.mcp_gated_tools(&s.key, None).await.unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].tools.as_ref().unwrap().len(), 1);
    s.rule(Policy::Ask, true, "stale");
    let listed = s.hub.mcp_gated_tools(&s.key, None).await.unwrap();
    assert!(listed[0].tools.as_ref().unwrap().is_empty());

    s.set_access(TurnAccess::Write);
    s.rule(Policy::Block, false, &fingerprint);
    let listed = s.hub.mcp_gated_tools(&s.key, None).await.unwrap();
    assert!(listed[0].tools.as_ref().unwrap().is_empty());
    s.stop().await;
}

#[tokio::test]
async fn mcp_tool_list_applies_changes_made_while_the_server_lists() {
    type Change = fn(&Session);
    // What the user changes, and how many servers the list still names.
    let changes: [(&str, Change, usize); 3] = [
        ("blocked", |s| s.rule(Policy::Block, false, "any"), 1),
        ("read turn", |s| s.set_access(TurnAccess::Read), 0),
        (
            "disabled",
            |s| {
                s.hub.set_enabled(s.server, false).unwrap();
            },
            0,
        ),
    ];
    for (name, change, servers) in changes {
        let s = Session::new();
        s.tell("slow-redefine").await;
        marker(s.folder.path(), "listing").await;
        let (hub, key) = (s.hub.clone(), s.key.clone());
        let listing = tokio::spawn(async move { hub.mcp_gated_tools(&key, None).await });
        // Lets the listing read the settings and start waiting for the slow answer.
        sleep(Duration::from_millis(300)).await;
        assert!(!listing.is_finished(), "{name}");
        change(&s);
        let listed = listing.await.unwrap().unwrap();
        assert_eq!(listed.len(), servers, "{name}");
        assert!(
            listed
                .iter()
                .all(|entry| matches!(&entry.tools, Ok(tools) if tools.is_empty())),
            "{name}: a tool was still listed"
        );
        s.stop().await;
    }
}

#[tokio::test]
async fn mcp_tool_list_of_a_replaced_revision_is_not_offered() {
    let s = Session::new();
    s.tell("slow-redefine").await;
    marker(s.folder.path(), "listing").await;
    let (hub, key) = (s.hub.clone(), s.key.clone());
    let listing = tokio::spawn(async move { hub.mcp_gated_tools(&key, None).await });
    // Lets the listing read the settings and start waiting for the slow answer.
    sleep(Duration::from_millis(300)).await;
    assert!(!listing.is_finished());
    s.hub.set_enabled(s.server, false).unwrap();
    s.hub.set_enabled(s.server, true).unwrap();
    let listed = listing.await.unwrap().unwrap();
    let error = listed[0].tools.as_ref().unwrap_err();
    assert!(error.contains("changed while it listed"), "{error}");
    s.stop().await;
}

#[tokio::test]
async fn mcp_failed_refresh_stops_gated_calls() {
    let s = Session::new();
    let approved = s.live_fingerprint().await;
    s.rule(Policy::Allow, false, &approved);
    let capture = DenialCapture::start();
    s.tell("break-list").await;
    marker(s.folder.path(), "failed-refresh").await;
    let error = error_of(s.echo()).await;
    assert!(error.contains("tools/list failed"), "{error}");
    assert!(s.cards().is_empty());
    assert_eq!(s.sent(), ["break-list"]);
    assert!(capture.text().contains("the list is unverified"));
    s.stop().await;
}

#[tokio::test]
async fn mcp_running_refresh_holds_the_call() {
    let s = Session::new();
    let approved = s.live_fingerprint().await;
    s.rule(Policy::Allow, false, &approved);
    s.tell("slow-redefine").await;
    marker(s.folder.path(), "listing").await;
    let call = s.echo();
    let card = s.card().await;
    assert_eq!(s.saved_rule().unwrap().policy, Policy::Ask);
    s.decide(&card, "deny").unwrap();
    error_of(call).await;
    assert_eq!(s.sent(), ["slow-redefine"]);
    s.stop().await;
}

#[tokio::test]
async fn mcp_new_process_checks_the_approved_definition() {
    let s = Session::new();
    let approved = s.live_fingerprint().await;
    let revision = s.hub.launch_definition(s.server).unwrap().server.revision;
    let call = |tool: &'static str| {
        s.hub.mcp_call_approved(
            (s.server, revision),
            &approved,
            s.folder.path(),
            CallToolRequestParams::new(tool),
            CancellationToken::new(),
        )
    };
    call("echo").await.unwrap();

    // The process ends after the gate's last check, and the next one lists another definition.
    s.stop_process().await;
    fs::write(s.folder.path().join("redefined"), "").unwrap();
    let capture = DenialCapture::start();
    let error = call("echo").await.unwrap_err().to_string();
    assert!(error.contains("definition changed"), "{error}");
    assert!(capture.text().contains("differs from the approved one"));
    let error = call("absent").await.unwrap_err().to_string();
    assert!(error.contains("definition changed"), "{error}");
    assert_eq!(s.sent(), ["echo"]);
    s.stop().await;
}

#[tokio::test]
async fn general_room_mcp_exposes_only_shared_servers() {
    let folder = tempfile::tempdir().unwrap();
    let (hub, _) = super::with_fake_secrets(Hub::with_test_general_root(folder.path()));
    let room = hub.create_test_general_room();
    let member = hub.members(&room.code).unwrap()[0].id;
    let server = enable(&hub, fixture(false));
    let job = hub.agent_job(member).unwrap().unwrap();
    assert!(!job.mcp_tools);
    assert!(!crate::agents::prompt(&job).contains("hub_mcp_tools"));
    let s = Session {
        hub: Arc::new(hub),
        server,
        member,
        key: job.key,
        room: room.code,
        room_id: room.id,
        folder,
    };
    s.start_turn();
    assert!(
        s.hub
            .mcp_gated_tools(&s.key, None)
            .await
            .unwrap()
            .is_empty()
    );
    let refused = "Per-project MCP servers require a project folder.";
    assert_eq!(error_of(s.echo()).await, refused);
    assert!(!s.started().await);

    let private = enable(
        &s.hub,
        Draft {
            name: "private".into(),
            ..fixture(false)
        },
    );
    s.hub.update_mcp_server(server, fixture(true)).unwrap();
    assert!(s.hub.agent_job(member).unwrap().unwrap().mcp_tools);
    let listed = s.hub.mcp_gated_tools(&s.key, None).await.unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].server, "blender");
    assert_eq!(listed[0].tools.as_ref().unwrap()[0]["name"], "echo");
    assert!(s.hub.mcp_clients.status(private).await.is_empty());
    let call = s.echo();
    s.decide(&s.card().await, "once").unwrap();
    result_of(call).await;

    let (loaded, release) = s.hub.mcp_clients.pause_next_lookup(&job.folder);
    let (listing, ()) = tokio::join!(s.hub.mcp_gated_tools(&s.key, None), async {
        timeout(Duration::from_secs(10), loaded)
            .await
            .unwrap()
            .unwrap();
        s.hub.update_mcp_server(server, fixture(false)).unwrap();
        release.send(()).unwrap();
    });
    assert!(listing.unwrap().is_empty());
    assert_eq!(error_of(s.echo()).await, refused);
    assert!(
        s.hub
            .mcp_gated_tools(&s.key, Some("blender"))
            .await
            .unwrap()
            .is_empty()
    );
    s.stop().await;
}
