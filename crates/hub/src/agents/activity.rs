//! In-memory activity for a Strix-launched agent turn, including plan steps and
//! current and completed tool calls. Activity comes from the CLI's NDJSON output
//! (`--output-format stream-json`) and `hub_plan` and is cleared when the turn ends.

use std::{
    collections::{HashSet, VecDeque},
    time::{Instant, SystemTime, UNIX_EPOCH},
};

use anyhow::Result;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::hub::{Hub, find_member};
use crate::permissions::MCP_CALL_TOOL;
use crate::text::estimate_tokens;

use super::Provider;

/// The number of tools is kept.
pub(crate) const MAX_RECENT: usize = 20;
/// The number of steps of the plan is kept.
pub(crate) const MAX_STEPS: usize = 30;
const MAX_TITLE_CHARS: usize = 200;
const MAX_DETAIL_CHARS: usize = 120;
const MAX_TOOL_TITLE_CHARS: usize = 100;
const MAX_TOOL_CHARS: usize = 80;
/// What one image in a tool result adds to an Antigravity session.
const IMAGE_TOKENS: i64 = 1_600;

/// A proposal's input holds the command, arguments and reason, which `hub/answer.rs` would copy
/// into other agents' prompts. Its activity shows the tool name only.
const MCP_PROPOSE_TOOL: &str = "mcp__strix__hub_mcp_propose";

/// The numerator carries the short description portion of a tool call, in order of priority.
const DETAIL_KEYS: [&str; 14] = [
    "command",
    "CommandLine",
    "file_path",
    "Path",
    "AbsolutePath",
    "TargetFile",
    "pattern",
    "Pattern",
    "query",
    "Query",
    "skill",
    "url",
    "Url",
    "description",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum StepStatus {
    Pending,
    InProgress,
    Done,
}

impl StepStatus {
    /// Use a few other spellings; unusual spellings are considered unused.
    pub(crate) fn parse(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "in_progress" | "in-progress" | "active" => Self::InProgress,
            "done" | "completed" => Self::Done,
            _ => Self::Pending,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Step {
    pub(crate) title: String,
    pub(crate) status: StepStatus,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct CurrentTool {
    pub(crate) tool: String,
    pub(crate) detail: String,
    /// The short title the provider wrote for a shell call.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) title: Option<String>,
    pub(crate) started_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct DoneTool {
    pub(crate) tool: String,
    pub(crate) detail: String,
    /// The short title the provider wrote for a shell call.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) title: Option<String>,
    pub(crate) seconds: i64,
}

/// The return form for the interface (`MemberView.activity`).
#[derive(Debug, Clone, Serialize)]
pub(crate) struct Activity {
    pub(crate) started_at: i64,
    pub(crate) steps: Vec<Step>,
    /// The latest start-up is still running.
    pub(crate) current: Option<CurrentTool>,
    /// The tool is done, old one.
    pub(crate) recent: Vec<DoneTool>,
}

/// It captures the progress of a turn at the time of reading.
#[derive(Debug, Clone)]
pub(crate) struct ActivitySnapshot {
    pub(crate) elapsed_secs: i64,
    pub(crate) total_tools: i64,
    pub(crate) steps: Vec<Step>,
    pub(crate) recent: Vec<DoneTool>,
}

#[derive(Debug)]
struct Running {
    id: String,
    tool: String,
    detail: String,
    title: Option<String>,
    started_at: i64,
    since: Instant,
}

/// The state of a running turn.
#[derive(Debug)]
pub(crate) struct TurnActivity {
    started_at: i64,
    total_tools: i64,
    served_tokens: i64,
    agy_tool_steps: HashSet<String>,
    steps: Vec<Step>,
    /// The order in which they started.
    running: Vec<Running>,
    recent: VecDeque<DoneTool>,
}

fn unix_now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// Combine into a line and cut up to a maximum of `max` characters.
fn one_line(s: &str, max: usize) -> String {
    let mut out = String::new();
    let mut len = 0;
    for word in s.split_whitespace() {
        if len > 0 {
            out.push(' ');
            len += 1;
        }
        // Just take one extra character to know that it has to be cut: the command can be very long.
        for c in word.chars().take(max + 1) {
            out.push(c);
            len += 1;
        }
        if len > max {
            break;
        }
    }
    if len > max {
        let mut cut: String = out.chars().take(max.saturating_sub(1)).collect();
        cut.push('…');
        return cut;
    }
    out
}

fn tool_name(name: &str) -> String {
    one_line(
        name.strip_prefix("mcp__strix__").unwrap_or(name),
        MAX_TOOL_CHARS,
    )
}

/// The name shown for a `hub_mcp_call`: the external server and tool it runs. Its input is never
/// shown, because `hub/answer.rs` copies activity into other agents' prompts.
fn external_call(input: &Value) -> String {
    let input = decoded(input);
    let (server, tool) = (unquote(&input["server"]), unquote(&input["tool"]));
    if server.is_empty() || tool.is_empty() {
        return "hub_mcp_call".into();
    }
    one_line(&format!("mcp__{server}__{tool}"), MAX_TOOL_CHARS)
}

/// The name and detail of a Codex MCP tool item.
fn codex_mcp_call(item: &Value) -> (String, String) {
    if item["server"] == "strix" && item["tool"] == "hub_mcp_call" {
        return (external_call(&item["arguments"]), String::new());
    }
    let tool = tool_name(item["tool"].as_str().unwrap_or("MCP"));
    if item["server"] == "strix" && item["tool"] == "hub_mcp_propose" {
        return (tool, String::new());
    }
    (tool, detail(&item["arguments"]))
}

/// Add the model to Claude subagent work, so it reads apart from the member's own.
/// An `Agent` call has the requested model. A subagent's event has the one it runs on.
fn with_subagent_model(tool: String, event: &Value, input: &Value) -> String {
    let model = if tool == "Agent" {
        &input["model"]
    } else if event["parent_tool_use_id"].is_string() {
        &event["message"]["model"]
    } else {
        return tool;
    };
    match model.as_str() {
        Some(model) => {
            let model = model.strip_prefix("claude-").unwrap_or(model);
            one_line(&format!("{tool} ({model})"), MAX_TOOL_CHARS)
        }
        None => tool,
    }
}

/// Plan update call: current at `steps`, not available as a tool.
fn is_plan_tool(tool: &str) -> bool {
    matches!(tool, "hub_plan" | "update_steps")
}

fn detail(params: &Value) -> String {
    DETAIL_KEYS
        .iter()
        .filter_map(|k| params[*k].as_str())
        .map(|s| one_line(s, MAX_DETAIL_CHARS))
        .find(|s| !s.is_empty())
        .unwrap_or_default()
}

/// The short title a provider wrote for a shell call, if any.
fn shell_title(name: &str, params: &Value) -> Option<String> {
    let raw = match name {
        "Bash" | "PowerShell" => &params["description"],
        "run_command" => &params["toolSummary"],
        // rules-check: allow rust-5-wildcard-arm tool names are an open set of provider strings
        _ => return None,
    };
    let title = one_line(&unquote(raw), MAX_TOOL_TITLE_CHARS);
    (!title.is_empty()).then_some(title)
}

/// The string can also be wrapped in a JSON flash.
fn unquote(v: &Value) -> String {
    let s = v.as_str().unwrap_or("");
    serde_json::from_str::<String>(s).unwrap_or_else(|_| s.to_string())
}

/// Values can be sent as JSON-containing strings.
fn decoded(v: &Value) -> Value {
    v.as_str()
        .and_then(|s| serde_json::from_str(s).ok())
        .unwrap_or_else(|| v.clone())
}

impl TurnActivity {
    pub(crate) fn new() -> Self {
        Self {
            started_at: unix_now(),
            total_tools: 0,
            served_tokens: 0,
            agy_tool_steps: HashSet::new(),
            steps: Vec::new(),
            running: Vec::new(),
            recent: VecDeque::new(),
        }
    }

    pub(crate) fn view(&self) -> Activity {
        Activity {
            started_at: self.started_at,
            steps: self.steps.clone(),
            current: self.running.last().map(|r| CurrentTool {
                tool: r.tool.clone(),
                detail: r.detail.clone(),
                title: r.title.clone(),
                started_at: r.started_at,
            }),
            recent: self.recent.iter().cloned().collect(),
        }
    }

    pub(crate) fn snapshot(&self) -> ActivitySnapshot {
        ActivitySnapshot {
            elapsed_secs: (unix_now() - self.started_at).max(0),
            total_tools: self.total_tools,
            steps: self.steps.clone(),
            recent: self.recent.iter().cloned().collect(),
        }
    }

    /// Replace the plan with a new list (title, status).
    pub(crate) fn set_steps<'a>(&mut self, steps: impl IntoIterator<Item = (&'a str, &'a str)>) {
        self.steps = steps
            .into_iter()
            .map(|(title, status)| Step {
                title: one_line(title, MAX_TITLE_CHARS),
                status: StepStatus::parse(status),
            })
            .filter(|s| !s.title.is_empty())
            .take(MAX_STEPS)
            .collect();
    }

    fn start(&mut self, id: &str, tool: String, detail: String, title: Option<String>) {
        if let Some(r) = self.running.iter_mut().find(|r| r.id == id) {
            r.tool = tool;
            r.detail = detail;
            r.title = title;
            return;
        }
        self.running.push(Running {
            id: id.to_string(),
            tool,
            detail,
            title,
            started_at: unix_now(),
            since: Instant::now(),
        });
    }

    /// `seconds`: CLI time is self-measured; otherwise it is calculated from the time it starts.
    fn finish(&mut self, id: &str, seconds: Option<f64>) {
        let Some(i) = self.running.iter().position(|r| r.id == id) else {
            return;
        };
        let r = self.running.remove(i);
        let seconds = seconds.unwrap_or_else(|| r.since.elapsed().as_secs_f64());
        self.total_tools += 1;
        self.recent.push_back(DoneTool {
            tool: r.tool,
            detail: r.detail,
            title: r.title,
            seconds: seconds.max(0.0).round() as i64,
        });
        while self.recent.len() > MAX_RECENT {
            self.recent.pop_front();
        }
    }

    /// Read an NDJSON event by Claude Code (`type`) or agy (`event`).
    pub(crate) fn apply(&mut self, v: &Value) {
        let event = v["type"].as_str().or_else(|| v["method"].as_str());
        match event {
            Some(
                "item.started" | "item.updated" | "item.completed" | "item/started"
                | "item/completed",
            ) => {
                let item = v.get("item").unwrap_or(&v["params"]["item"]);
                let Some(id) = item["id"].as_str() else {
                    return;
                };
                let kind = item["type"].as_str().unwrap_or("");
                if kind == "todo_list" {
                    if let Some(items) = item["items"].as_array() {
                        self.set_steps(items.iter().map(|s| {
                            (
                                s["text"].as_str().unwrap_or(""),
                                if s["completed"] == true {
                                    "done"
                                } else {
                                    "pending"
                                },
                            )
                        }));
                    }
                    return;
                }
                let (tool, description) = match kind {
                    "command_execution" | "commandExecution" => ("Shell".to_string(), detail(item)),
                    "mcp_tool_call" | "mcpToolCall" => codex_mcp_call(item),
                    "file_change" | "fileChange" => (
                        "Edit".to_string(),
                        item["changes"]
                            .as_array()
                            .map(|c| {
                                c.iter()
                                    .filter_map(|v| v["path"].as_str())
                                    .collect::<Vec<_>>()
                                    .join(", ")
                            })
                            .unwrap_or_default(),
                    ),
                    "web_search" | "webSearch" => ("Web search".to_string(), detail(item)),
                    _ => return,
                };
                if is_plan_tool(&tool) {
                    return;
                }
                self.start(id, tool, one_line(&description, MAX_DETAIL_CHARS), None);
                if matches!(event, Some("item.completed" | "item/completed")) {
                    self.finish(id, None);
                }
            }
            Some("assistant") => {
                for c in content(v, "tool_use") {
                    let (Some(id), Some(name)) = (c["id"].as_str(), c["name"].as_str()) else {
                        continue;
                    };
                    let (tool, detail) = if name == MCP_CALL_TOOL {
                        (external_call(&c["input"]), String::new())
                    } else if name == MCP_PROPOSE_TOOL {
                        (tool_name(name), String::new())
                    } else {
                        (tool_name(name), detail(&c["input"]))
                    };
                    if !is_plan_tool(&tool) {
                        let tool = with_subagent_model(tool, v, &c["input"]);
                        let title = shell_title(name, &c["input"]);
                        self.start(id, tool, detail, title);
                    }
                }
            }
            Some("user") => {
                for c in content(v, "tool_result") {
                    if let Some(id) = c["tool_use_id"].as_str() {
                        self.finish(id, None);
                    }
                }
            }
            _ if v["event"] == "step_update" => self.apply_agy_step(&v["step_update"]),
            _ => {}
        }
    }

    fn apply_agy_step(&mut self, s: &Value) {
        if s["step_type"] != "tool" {
            return;
        }
        let Some(name) = s["tool_name"]
            .as_str()
            .or_else(|| s["tool_info"]["name"].as_str())
        else {
            return;
        };
        let mut name = name.to_string();
        let mut params = s["tool_info"]["parameters"].clone();
        let mut external_tool = !name.starts_with("mcp__strix__");
        // The MCP tool is called by `call_mcp_tool` (ServerName, ToolName, Arguments).
        if name == "call_mcp_tool" {
            let (server, tool) = (unquote(&params["ServerName"]), unquote(&params["ToolName"]));
            external_tool = !server.is_empty() && server != "strix";
            if !tool.is_empty() {
                name = format!("mcp__{server}__{tool}");
                params = decoded(&params["Arguments"]);
            }
        }
        if name == MCP_CALL_TOOL {
            external_tool = true;
            name = external_call(&params);
            params = Value::Null;
        }
        if name == MCP_PROPOSE_TOOL {
            params = Value::Null;
        }
        let tool = tool_name(&name);
        if tool == "update_steps" {
            if let Some(steps) = decoded(&params["steps"]).as_array() {
                self.set_steps(steps.iter().map(|s| {
                    (
                        s["title"].as_str().unwrap_or(""),
                        s["status"].as_str().unwrap_or(""),
                    )
                }));
            }
            return;
        }
        if is_plan_tool(&tool) {
            return;
        }
        // A child conversation has its own step indices. Count each tool step only once.
        let id = format!(
            "{}:{}",
            s["conversation_id"].as_str().unwrap_or(""),
            s["step_index"]
        );
        if external_tool && !s["step_index"].is_null() {
            self.agy_tool_steps.insert(id.clone());
        }
        let title = shell_title(&name, &params);
        self.start(&id, tool, detail(&params), title);
        if matches!(
            s["state"].as_str(),
            Some("DONE" | "ERROR" | "FAILED" | "CANCELED" | "CANCELLED")
        ) {
            self.finish(&id, s["duration_seconds"].as_f64());
        }
    }
}

/// The `kind` blocks in the `message.content` of a Claude Code event.
fn content<'a>(v: &'a Value, kind: &'a str) -> impl Iterator<Item = &'a Value> {
    v["message"]["content"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(move |c| c["type"] == kind)
}

/// Keeping the activity of a turn; leaving (song, error, overtime, stopped) is deleted.
pub(crate) struct ActivityGuard<'a> {
    hub: &'a Hub,
    member_id: i64,
}

impl Drop for ActivityGuard<'_> {
    fn drop(&mut self) {
        self.hub.clear_activity(self.member_id);
    }
}

impl Hub {
    /// Start tracking a new turn of agents, erase what's in the previous turn.
    pub(crate) fn begin_activity(&self, member_id: i64) -> ActivityGuard<'_> {
        crate::lock_or_recover(&self.activity, "activity").insert(member_id, TurnActivity::new());
        ActivityGuard {
            hub: self,
            member_id,
        }
    }

    pub(crate) fn clear_activity(&self, member_id: i64) {
        crate::lock_or_recover(&self.activity, "activity").remove(&member_id);
    }

    pub(crate) fn activity_view(&self, member_id: i64) -> Option<Activity> {
        crate::lock_or_recover(&self.activity, "activity")
            .get(&member_id)
            .map(TurnActivity::view)
    }

    pub(crate) fn snapshot_activity(&self, member_id: i64) -> Option<ActivitySnapshot> {
        crate::lock_or_recover(&self.activity, "activity")
            .get(&member_id)
            .map(TurnActivity::snapshot)
    }

    /// Account for MCP text returned to a running Antigravity turn.
    pub(crate) fn note_served(&self, member_key: &str, text: &str) {
        self.add_served(member_key, estimate_tokens(text) as i64);
    }

    /// Account for images returned to a running Antigravity turn.
    pub(crate) fn note_served_images(&self, member_key: &str, images: usize) {
        self.add_served(member_key, (images as i64).saturating_mul(IMAGE_TOKENS));
    }

    fn add_served(&self, member_key: &str, tokens: i64) {
        let Ok(Some(member)) = find_member(&self.conn(), member_key) else {
            return;
        };
        if Provider::from_stored_app(&member.app) != Provider::Antigravity {
            return;
        }
        if let Some(turn) = crate::lock_or_recover(&self.activity, "activity").get_mut(&member.id) {
            turn.served_tokens = turn.served_tokens.saturating_add(tokens);
        }
    }

    /// Return the measured MCP tokens and distinct non-Strix tool steps for the turn.
    pub(crate) fn turn_measure(&self, member_id: i64) -> Option<(i64, i64)> {
        crate::lock_or_recover(&self.activity, "activity")
            .get(&member_id)
            .map(|turn| (turn.served_tokens, turn.agy_tool_steps.len() as i64))
    }

    /// A stdout line of the turn is running.
    pub(crate) fn note_agent_output(&self, member_id: i64, line: &[u8]) {
        let line = line.trim_ascii();
        if !line.starts_with(b"{") {
            return;
        }
        let Ok(v) = serde_json::from_slice::<Value>(line) else {
            return;
        };
        if let Some(turn) = crate::lock_or_recover(&self.activity, "activity").get_mut(&member_id) {
            turn.apply(&v);
        }
    }

    /// `hub_plan` tool: agent reporting the plan of turn (title, status).
    pub(crate) fn plan(&self, key: &str, steps: &[(String, String)]) -> Result<String> {
        let m = self.member(key)?;
        match crate::lock_or_recover(&self.activity, "activity").get_mut(&m.id) {
            Some(turn) => {
                turn.set_steps(steps.iter().map(|(t, s)| (t.as_str(), s.as_str())));
                Ok("ok".into())
            }
            None => Ok(
                "Ignored: Strix shows plans only for active turns of agents it launched.".into(),
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn codex_events_show_tools_and_plan_without_agent_messages() {
        let mut turn = super::TurnActivity::new();
        turn.apply(&serde_json::json!({"type":"item.started","item":{"id":"1","type":"command_execution","command":"cargo test"}}));
        assert_eq!(turn.view().current.unwrap().detail, "cargo test");
        turn.apply(&serde_json::json!({"type":"item.completed","item":{"id":"1","type":"command_execution","command":"cargo test"}}));
        assert!(turn.view().current.is_none());
        assert_eq!(turn.snapshot().total_tools, 1);
        turn.apply(&serde_json::json!({"type":"item.updated","item":{"id":"plan","type":"todo_list","items":[{"text":"Check","completed":true},{"text":"Build","completed":false}]}}));
        assert_eq!(turn.view().steps[0].status, super::StepStatus::Done);
        assert_eq!(turn.view().steps[1].status, super::StepStatus::Pending);
        turn.apply(&serde_json::json!({"type":"item.completed","item":{"id":"reply","type":"agent_message","text":"Done"}}));
        assert_eq!(turn.snapshot().total_tools, 1);
    }
    use serde_json::json;

    use super::*;
    use crate::agents::Provider;

    fn tool_use(id: &str, name: &str, input: Value) -> Value {
        json!({"type":"assistant","message":{"content":[{"type":"tool_use","id":id,"name":name,"input":input}]}})
    }

    fn tool_result(id: &str) -> Value {
        json!({"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":id,"content":"x"}]}})
    }

    fn agy_tool(index: i64, state: &str, name: &str, params: Value) -> Value {
        json!({"event":"step_update","step_update":{"conversation_id":"c","step_index":index,"state":state,
            "step_type":"tool","tool_name":name,"tool_info":{"name":name,"parameters":params}}})
    }

    /// Arguments that would show as detail if the call were read like any other tool.
    fn mcp_call_input() -> Value {
        json!({"member_key":"mk_x","server":"blender","tool":"echo",
            "arguments":{"command":"private-command","query":"private-query"}})
    }

    fn assert_names_the_external_tool(turn: &TurnActivity) {
        let current = turn.view().current.unwrap();
        assert_eq!(
            (
                current.tool.as_str(),
                current.detail.as_str(),
                current.title
            ),
            ("mcp__blender__echo", "", None)
        );
    }

    #[test]
    fn claude_mcp_call_shows_the_external_server_and_tool() {
        let mut a = TurnActivity::new();
        a.apply(&tool_use("1", "mcp__strix__hub_mcp_call", mcp_call_input()));
        assert_names_the_external_tool(&a);
        a.apply(&tool_result("1"));
        assert_eq!(a.view().recent[0].tool, "mcp__blender__echo");
        assert_eq!(a.view().recent[0].detail, "");
        assert_eq!(a.snapshot().total_tools, 1);
    }

    #[test]
    fn codex_mcp_call_shows_the_external_server_and_tool() {
        let shapes = [
            ("type", "item.started", "mcp_tool_call"),
            ("method", "item/started", "mcpToolCall"),
        ];
        for (field, event, kind) in shapes {
            let item = json!({"id":"1","type":kind,"server":"strix","tool":"hub_mcp_call",
                "arguments":mcp_call_input()});
            let mut message = json!({ field: event });
            if field == "type" {
                message["item"] = item;
            } else {
                message["params"] = json!({"item": item});
            }
            let mut a = TurnActivity::new();
            a.apply(&message);
            assert_names_the_external_tool(&a);
        }
    }

    #[test]
    fn agy_mcp_call_is_an_external_tool_step() {
        let mut a = TurnActivity::new();
        let params = json!({"ServerName":"strix","ToolName":"hub_mcp_call",
            "Arguments":mcp_call_input().to_string()});
        a.apply(&agy_tool(1, "ACTIVE", "call_mcp_tool", params.clone()));
        assert_names_the_external_tool(&a);
        a.apply(&agy_tool(1, "DONE", "call_mcp_tool", params));
        assert_eq!(a.view().recent[0].tool, "mcp__blender__echo");
        assert_eq!(a.view().recent[0].detail, "");
        assert_eq!(a.agy_tool_steps.len(), 1);

        // Other Strix tools still do not count.
        a.apply(&agy_tool(
            2,
            "DONE",
            "call_mcp_tool",
            json!({"ServerName":"strix","ToolName":"hub_read","Arguments":{}}),
        ));
        assert_eq!(a.agy_tool_steps.len(), 1);
    }

    #[test]
    fn an_mcp_proposal_shows_no_input_on_any_provider() {
        let input = json!({"name":"playwright","command":"npx","args":["private-arg"],
            "reason":"private reason"});
        let claude = tool_use("1", "mcp__strix__hub_mcp_propose", input.clone());
        let codex = json!({"type":"item.started","item":{"id":"1","type":"mcp_tool_call",
            "server":"strix","tool":"hub_mcp_propose","arguments":input}});
        let agy = agy_tool(
            1,
            "ACTIVE",
            "call_mcp_tool",
            json!({"ServerName":"strix","ToolName":"hub_mcp_propose","Arguments":input.to_string()}),
        );
        for event in [claude, codex, agy] {
            let mut a = TurnActivity::new();
            a.apply(&event);
            let current = a.view().current.unwrap();
            assert_eq!(
                (current.tool.as_str(), current.detail.as_str()),
                ("hub_mcp_propose", "")
            );
            assert_eq!(current.title, None);
        }
    }

    #[test]
    fn claude_parallel_tools_show_latest_running() {
        let mut a = TurnActivity::new();
        a.apply(&tool_use(
            "1",
            "Bash",
            json!({"command":"cargo test\n  --all","description":"run tests"}),
        ));
        a.apply(&tool_use(
            "2",
            "Grep",
            json!({"pattern":"fn main","path":"src"}),
        ));
        let v = a.view();
        let cur = v.current.unwrap();
        assert_eq!(
            (cur.tool.as_str(), cur.detail.as_str()),
            ("Grep", "fn main")
        );
        assert_eq!(cur.title, None);
        // The newer tool is done first: go back to the tool still running.
        a.apply(&tool_result("2"));
        let v = a.view();
        let cur = v.current.unwrap();
        assert_eq!(cur.detail, "cargo test --all");
        assert_eq!(cur.title.as_deref(), Some("run tests"));
        assert_eq!(v.recent.len(), 1);
        assert_eq!(v.recent[0].tool, "Grep");
        a.apply(&tool_result("1"));
        let v = a.view();
        assert!(v.current.is_none());
        assert_eq!(
            v.recent.iter().map(|r| r.tool.as_str()).collect::<Vec<_>>(),
            ["Grep", "Bash"]
        );
        assert_eq!(v.recent[1].title.as_deref(), Some("run tests"));
        assert_eq!(v.recent[1].detail, "cargo test --all");
    }

    #[test]
    fn claude_powershell_description_becomes_title() {
        let mut a = TurnActivity::new();
        a.apply(&tool_use(
            "1",
            "PowerShell",
            json!({"command":"Get-ChildItem","description":"List files"}),
        ));
        let cur = a.view().current.unwrap();
        assert_eq!(cur.title.as_deref(), Some("List files"));
        assert_eq!(cur.detail, "Get-ChildItem");
    }

    #[test]
    fn shell_without_a_usable_description_has_no_title() {
        let mut a = TurnActivity::new();
        a.apply(&tool_use("1", "Bash", json!({"command":"ls"})));
        let cur = a.view().current.unwrap();
        assert_eq!((cur.title, cur.detail.as_str()), (None, "ls"));
        a.apply(&tool_use(
            "2",
            "Bash",
            json!({"command":"pwd","description":"   "}),
        ));
        let cur = a.view().current.unwrap();
        assert_eq!((cur.title, cur.detail.as_str()), (None, "pwd"));
    }

    #[test]
    fn only_shell_tools_carry_a_title() {
        let mut a = TurnActivity::new();
        a.apply(&tool_use("1", "Read", json!({"file_path":"a.rs"})));
        assert_eq!(a.view().current.unwrap().title, None);
        a.apply(&tool_use("2", "Grep", json!({"pattern":"fn main"})));
        assert_eq!(a.view().current.unwrap().title, None);
        a.apply(&tool_use(
            "3",
            "Agent",
            json!({"description":"Build the CLI"}),
        ));
        let cur = a.view().current.unwrap();
        assert_eq!((cur.title, cur.detail.as_str()), (None, "Build the CLI"));
    }

    #[test]
    fn subagent_shell_call_keeps_its_title() {
        let mut a = TurnActivity::new();
        let mut child = tool_use(
            "child",
            "Bash",
            json!({"command":"ls","description":"List"}),
        );
        child["message"]["model"] = json!("claude-sonnet-5-5");
        child["parent_tool_use_id"] = json!("agent");
        a.apply(&child);
        let cur = a.view().current.unwrap();
        assert_eq!(cur.tool, "Bash (sonnet-5-5)");
        assert_eq!(cur.title.as_deref(), Some("List"));
    }

    #[test]
    fn agy_run_command_summary_becomes_title() {
        let mut a = TurnActivity::new();
        a.apply(&agy_tool(
            1,
            "ACTIVE",
            "run_command",
            json!({"CommandLine":"echo hi","toolSummary":"Echo hi"}),
        ));
        let cur = a.view().current.unwrap();
        assert_eq!(cur.title.as_deref(), Some("Echo hi"));
        assert_eq!(cur.detail, "echo hi");

        a.apply(&agy_tool(
            2,
            "ACTIVE",
            "run_command",
            json!({"CommandLine":"\"echo hi\"","toolSummary":"\"Echo hi\""}),
        ));
        assert_eq!(a.view().current.unwrap().title.as_deref(), Some("Echo hi"));

        let mut done = agy_tool(
            2,
            "DONE",
            "run_command",
            json!({"CommandLine":"echo hi","toolSummary":"Echo hi"}),
        );
        done["step_update"]["duration_seconds"] = json!(1.0);
        a.apply(&done);
        assert_eq!(a.view().recent[0].title.as_deref(), Some("Echo hi"));
    }

    #[test]
    fn codex_commands_have_no_title() {
        let mut a = TurnActivity::new();
        a.apply(&json!({"type":"item.started","item":{"id":"1","type":"command_execution","command":"cargo test"}}));
        assert_eq!(a.view().current.unwrap().title, None);
    }

    #[test]
    fn tool_title_is_one_short_line() {
        let long = format!("line one\nline two {}", "x".repeat(300));
        let title = shell_title("Bash", &json!({"description": long})).unwrap();
        assert_eq!(title.chars().count(), MAX_TOOL_TITLE_CHARS);
        assert!(title.starts_with("line one line two x") && title.ends_with('…'));
    }

    #[test]
    fn saved_tools_without_a_title_still_load() {
        let old: Vec<DoneTool> =
            serde_json::from_str(r#"[{"tool":"Bash","detail":"ls","seconds":1}]"#).unwrap();
        assert_eq!(old[0].title, None);

        let tool = |title: Option<&str>| DoneTool {
            tool: "Bash".into(),
            detail: "ls".into(),
            title: title.map(String::from),
            seconds: 1,
        };
        let plain = serde_json::to_value(tool(None)).unwrap();
        assert!(plain.get("title").is_none());
        let titled = serde_json::to_value(tool(Some("List"))).unwrap();
        assert_eq!(titled["title"], "List");
    }

    #[test]
    fn claude_subagent_work_names_its_model() {
        let mut a = TurnActivity::new();
        let current = |a: &TurnActivity| a.view().current.unwrap().tool;

        let mut own = tool_use("own", "Read", json!({"file_path":"a.rs"}));
        own["message"]["model"] = json!("claude-opus-5-5");
        own["parent_tool_use_id"] = json!(null);
        a.apply(&own);
        assert_eq!(current(&a), "Read");
        a.apply(&tool_result("own"));

        a.apply(&tool_use(
            "agent",
            "Agent",
            json!({"model":"sonnet","description":"Build the CLI"}),
        ));
        assert_eq!(current(&a), "Agent (sonnet)");
        assert_eq!(a.view().current.unwrap().detail, "Build the CLI");

        let mut child = tool_use("child", "Write", json!({"file_path":"b.rs"}));
        child["message"]["model"] = json!("claude-sonnet-5-5");
        child["parent_tool_use_id"] = json!("agent");
        a.apply(&child);
        assert_eq!(current(&a), "Write (sonnet-5-5)");
        a.apply(&tool_result("child"));
        assert_eq!(current(&a), "Agent (sonnet)");
        a.apply(&tool_result("agent"));

        // Without a requested model the row shows the tool name alone.
        a.apply(&tool_use("default", "Agent", json!({"description":"x"})));
        assert_eq!(current(&a), "Agent");
    }

    #[test]
    fn plan_calls_are_hidden_and_strix_prefix_dropped() {
        let mut a = TurnActivity::new();
        a.apply(&tool_use("1", "mcp__strix__hub_plan", json!({"steps":[]})));
        a.apply(&tool_result("1"));
        assert!(a.view().current.is_none() && a.view().recent.is_empty());
        a.apply(&tool_use(
            "2",
            "mcp__strix__hub_read",
            json!({"member_key":"mk_x"}),
        ));
        let cur = a.view().current.unwrap();
        assert_eq!((cur.tool.as_str(), cur.detail.as_str()), ("hub_read", ""));
        // Strange events and chain-shaped content don't damage anything.
        a.apply(&json!({"type":"user","message":{"content":"text"}}));
        a.apply(&json!({"type":"rate_limit_event"}));
        assert!(a.view().current.is_some());
    }

    #[test]
    fn detail_is_one_short_line() {
        let long = "đ".repeat(500);
        let d = detail(&json!({"command": format!("echo\n{long}")}));
        assert_eq!(d.chars().count(), MAX_DETAIL_CHARS);
        assert!(d.starts_with("echo đđ") && d.ends_with('…'), "{d}");
        assert_eq!(one_line("a  b\nc", 5), "a b c");
        assert_eq!(one_line("abcdef", 5), "abcd…");
        assert_eq!(
            detail(&json!({"command":"  ","url":"http://x"})),
            "http://x"
        );
        assert_eq!(detail(&json!(null)), "");
    }

    #[test]
    fn agy_events_give_plan_and_tools() {
        let mut a = TurnActivity::new();
        let steps = json!({"steps":[{"status":"in_progress","title":"Read a.txt"},{"status":"pending","title":"Respond"}]});
        a.apply(&agy_tool(3, "ACTIVE", "update_steps", steps.clone()));
        a.apply(&agy_tool(3, "DONE", "update_steps", steps));
        let v = a.view();
        assert_eq!(v.steps.len(), 2);
        assert_eq!(v.steps[0].status, StepStatus::InProgress);
        assert!(v.current.is_none() && v.recent.is_empty());

        a.apply(&agy_tool(
            4,
            "ACTIVE",
            "read_file",
            json!({"Path":"C:\\a.txt"}),
        ));
        assert_eq!(a.view().current.unwrap().detail, "C:\\a.txt");
        let mut done = agy_tool(4, "DONE", "read_file", json!({"Path":"C:\\a.txt"}));
        done["step_update"]["duration_seconds"] = json!(2.6);
        a.apply(&done);
        let v = a.view();
        assert!(v.current.is_none());
        assert_eq!(
            (v.recent[0].tool.as_str(), v.recent[0].seconds),
            ("read_file", 3)
        );

        a.apply(&agy_tool(5, "ACTIVE", "call_mcp_tool",
            json!({"ServerName":"strix","ToolName":"hub_search","Arguments":"{\"query\":\"error\"}"})));
        let cur = a.view().current.unwrap();
        assert_eq!(
            (cur.tool.as_str(), cur.detail.as_str()),
            ("hub_search", "error")
        );
        a.apply(&agy_tool(
            6,
            "ACTIVE",
            "call_mcp_tool",
            json!({"ServerName":"strix","ToolName":"hub_plan","Arguments":{}}),
        ));
        assert_eq!(a.view().current.unwrap().tool, "hub_search");
        // Steps are not tools.
        a.apply(&json!({"event":"step_update","step_update":{"step_index":7,"state":"ACTIVE","step_type":"agent_response"}}));
        assert_eq!(a.view().current.unwrap().tool, "hub_search");
    }

    #[test]
    fn agy_counts_distinct_non_strix_tool_steps() {
        let mut turn = TurnActivity::new();
        for index in 1..=2 {
            for state in ["ACTIVE", "DONE"] {
                turn.apply(&agy_tool(index, state, "read_file", json!({})));
            }
        }
        let mut child = agy_tool(
            1,
            "DONE",
            "call_mcp_tool",
            json!({
                "ServerName":"external", "ToolName":"read_document"
            }),
        );
        child["step_update"]["conversation_id"] = json!("child");
        turn.apply(&child);
        for state in ["ACTIVE", "DONE"] {
            turn.apply(&agy_tool(
                3,
                state,
                "call_mcp_tool",
                json!({
                    "ServerName":"\"strix\"", "ToolName":"hub_read"
                }),
            ));
        }
        assert_eq!(turn.agy_tool_steps.len(), 3);
        turn.apply(&agy_tool(
            4,
            "DONE",
            "update_steps",
            json!({"steps":[{"title":"Read the file","status":"done"}]}),
        ));
        assert_eq!(turn.agy_tool_steps.len(), 3);
        assert_eq!(turn.view().steps[0].status, StepStatus::Done);
    }

    #[test]
    fn recent_and_steps_are_capped() {
        let mut a = TurnActivity::new();
        for i in 0..25 {
            a.apply(&tool_use(&i.to_string(), &format!("T{i}"), json!({})));
            a.apply(&tool_result(&i.to_string()));
        }
        let v = a.view();
        assert_eq!(v.recent.len(), MAX_RECENT);
        assert_eq!(
            (v.recent[0].tool.as_str(), v.recent[19].tool.as_str()),
            ("T5", "T24")
        );
        let many: Vec<(String, String)> = (0..50)
            .map(|i| (format!("Step {i}"), "completed".into()))
            .collect();
        a.set_steps(many.iter().map(|(t, s)| (t.as_str(), s.as_str())));
        assert_eq!(a.view().steps.len(), MAX_STEPS);
        assert_eq!(a.view().steps[0].status, StepStatus::Done);
    }

    #[test]
    fn member_activity_follows_the_turn_not_the_status() {
        let dir = tempfile::tempdir().unwrap();
        let hub = Hub::new(crate::db::open_in_memory().unwrap());
        let room = hub
            .create_room("", "Work", Some(dir.path().to_str().unwrap()), "review")
            .unwrap();
        let id = hub
            .launch_test_agent(&room.code, Provider::Claude, &["Code"])
            .unwrap();
        let key = hub.agent_job(id).unwrap().unwrap().key;
        let view = || hub.members(&room.code).unwrap().remove(0);
        let set_status = |s: &str| {
            hub.status(&key, s).unwrap();
        };
        let plan = [("Implement".to_string(), "in_progress".to_string())];
        // It's not my turn yet: the plan has been abandoned.
        assert!(hub.plan(&key, &plan).unwrap().starts_with("Ignored"));
        assert!(hub.plan("mk_sai", &plan).is_err());

        let turn = hub.begin_activity(id);
        assert_eq!(hub.plan(&key, &plan).unwrap(), "ok");
        hub.note_agent_output(
            id,
            tool_use("1", "Bash", json!({"command":"ls"}))
                .to_string()
                .as_bytes(),
        );
        hub.note_agent_output(id, b"khong phai json");
        set_status("working");
        let json = serde_json::to_value(view()).unwrap();
        let a = &json["activity"];
        assert!(a["started_at"].as_i64().unwrap() > 0);
        assert_eq!(
            a["steps"],
            json!([{"title":"Implement","status":"in_progress"}])
        );
        assert_eq!(a["current"]["tool"], "Bash");
        assert_eq!(a["current"]["detail"], "ls");
        assert_eq!(a["recent"], json!([]));
        // The agent notifies itself done/waiting in the middle of the turn: the turn is still running so the progress is still.
        for s in ["done", "waiting"] {
            set_status(s);
            assert!(view().activity.is_some(), "{s}");
        }
        drop(turn);
        assert!(serde_json::to_value(view()).unwrap()["activity"].is_null());

        // The slide's just starting to clear.
        let _turn = hub.begin_activity(id);
        let a = view().activity.unwrap();
        assert!(a.steps.is_empty() && a.current.is_none() && a.recent.is_empty());
        // Stop, reopen, get out of the room. Get out of the room.
        hub.stop_agent(id);
        assert!(hub.activity_view(id).is_none());
        // The late line doesn't rebuild activity.
        hub.note_agent_output(id, tool_result("1").to_string().as_bytes());
        assert!(hub.activity_view(id).is_none());
    }

    #[test]
    fn snapshot_activity_counts_all_tools_and_clears_on_drop() {
        let dir = tempfile::tempdir().unwrap();
        let hub = Hub::new(crate::db::open_in_memory().unwrap());
        let room = hub
            .create_room("", "Work", Some(dir.path().to_str().unwrap()), "review")
            .unwrap();
        let id = hub
            .launch_test_agent(&room.code, Provider::Claude, &["Code"])
            .unwrap();
        let key = hub.agent_job(id).unwrap().unwrap().key;
        assert!(hub.snapshot_activity(id).is_none());

        let turn = hub.begin_activity(id);
        hub.plan(
            &key,
            &[
                ("Read the code".into(), "done".into()),
                ("Fix the bug".into(), "in_progress".into()),
            ],
        )
        .unwrap();
        for i in 0..25 {
            hub.note_agent_output(
                id,
                tool_use(&i.to_string(), &format!("T{i}"), json!({}))
                    .to_string()
                    .as_bytes(),
            );
            hub.note_agent_output(id, tool_result(&i.to_string()).to_string().as_bytes());
        }
        // The machine is still running, not counting the `total_tools`.
        hub.note_agent_output(
            id,
            tool_use("running", "Bash", json!({"command": "cargo test"}))
                .to_string()
                .as_bytes(),
        );

        let snap = hub.snapshot_activity(id).unwrap();
        assert!(snap.elapsed_secs >= 0);
        assert_eq!(snap.total_tools, 25);
        assert_eq!(snap.recent.len(), MAX_RECENT);
        assert_eq!(
            (snap.recent[0].tool.as_str(), snap.recent[19].tool.as_str()),
            ("T5", "T24")
        );
        assert_eq!(snap.steps.len(), 2);
        assert_eq!(snap.steps[0].title, "Read the code");
        assert_eq!(snap.steps[0].status, StepStatus::Done);
        assert_eq!(snap.steps[1].status, StepStatus::InProgress);

        // Check that `Step` and `DoneTool` support `Deserialize` and `Serialize`.
        let steps_json = serde_json::to_string(&snap.steps).unwrap();
        let parsed_steps: Vec<Step> = serde_json::from_str(&steps_json).unwrap();
        assert_eq!(parsed_steps, snap.steps);
        let recent_json = serde_json::to_string(&snap.recent).unwrap();
        let parsed_recent: Vec<DoneTool> = serde_json::from_str(&recent_json).unwrap();
        assert_eq!(parsed_recent.len(), MAX_RECENT);
        assert_eq!(parsed_recent[0].tool, "T5");

        drop(turn);
        assert!(hub.snapshot_activity(id).is_none());
    }
}
