use serde::{Deserialize, Serialize};

#[derive(Default, Deserialize)]
#[serde(default)]
pub(crate) struct Room {
    pub(crate) code: String,
    pub(crate) name: String,
    pub(crate) project: Option<String>,
    pub(crate) mode: String,
    pub(crate) flow: Option<String>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
pub(crate) struct Details {
    pub(crate) room: Option<Room>,
    pub(crate) members: Vec<Member>,
    pub(crate) handoffs: Vec<Handoff>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
pub(crate) struct Member {
    pub(crate) id: i64,
    pub(crate) label: String,
    pub(crate) asleep: bool,
    pub(crate) status: String,
    pub(crate) labels: Vec<Label>,
    pub(crate) master: bool,
    pub(crate) role: Option<String>,
    pub(crate) branch: Option<String>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
pub(crate) struct Handoff {
    pub(crate) status: String,
    pub(crate) id: i64,
    pub(crate) from: Option<String>,
    pub(crate) to_role: String,
    pub(crate) brief: String,
}

#[derive(Default, Deserialize)]
#[serde(default)]
pub(crate) struct Posted {
    pub(crate) id: i64,
}

#[derive(Default, Deserialize)]
#[serde(default)]
pub(crate) struct Label {
    pub(crate) id: i64,
    pub(crate) name: String,
    pub(crate) writes_code: bool,
    pub(crate) builtin: Option<bool>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
pub(crate) struct Permission {
    pub(crate) status: String,
    pub(crate) id: i64,
    pub(crate) from: Option<String>,
    pub(crate) role: Option<String>,
    pub(crate) command: String,
    pub(crate) dangerous: bool,
    pub(crate) rule: String,
}

#[derive(Default, Deserialize)]
#[serde(default)]
pub(crate) struct Linked {
    pub(crate) linked: String,
}

#[derive(Default, Deserialize)]
#[serde(default)]
pub(crate) struct File {
    pub(crate) id: i64,
    pub(crate) path: String,
    pub(crate) bytes: i64,
    pub(crate) from: Option<String>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
pub(crate) struct Canvas {
    pub(crate) pages: Vec<Page>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
pub(crate) struct Page {
    pub(crate) name: String,
    pub(crate) boards: Vec<Board>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
pub(crate) struct Board {
    pub(crate) file: String,
}

#[derive(Default, Deserialize)]
#[serde(default)]
pub(crate) struct Environment {
    pub(crate) warning: Option<String>,
    pub(crate) folder: Option<String>,
    pub(crate) git: Option<Git>,
    pub(crate) agents_connected: i64,
    pub(crate) agents: i64,
    pub(crate) context: Context,
    pub(crate) members: Vec<Member>,
    pub(crate) prs: Vec<PullRequest>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
pub(crate) struct Git {
    pub(crate) branch: Option<String>,
    pub(crate) ahead: i64,
    pub(crate) behind: i64,
    pub(crate) dirty: i64,
    pub(crate) repo: Option<String>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
pub(crate) struct Context {
    pub(crate) used: i64,
    pub(crate) budget: i64,
}

#[derive(Default, Deserialize)]
#[serde(default)]
pub(crate) struct PullRequest {
    pub(crate) checks: String,
    pub(crate) failing: String,
    pub(crate) number: i64,
    pub(crate) state: String,
    pub(crate) title: String,
    pub(crate) additions: i64,
    pub(crate) deletions: i64,
    pub(crate) review: String,
    pub(crate) conflict: bool,
}

#[derive(Default, Deserialize)]
#[serde(default)]
pub(crate) struct Message {
    pub(crate) id: i64,
    pub(crate) role: Option<String>,
    pub(crate) kind: String,
    pub(crate) from: String,
    pub(crate) body: String,
}

#[derive(Default, Deserialize)]
#[serde(default)]
pub(crate) struct Defaults {
    pub(crate) providers: Vec<Provider>,
}

#[derive(Default, Deserialize, Serialize)]
#[serde(default)]
pub(crate) struct Provider {
    pub(crate) enabled: bool,
    // Forward provider settings that the CLI does not interpret.
    #[serde(flatten)]
    pub(crate) extra: serde_json::Map<String, serde_json::Value>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
pub(crate) struct Plan {
    pub(crate) id: i64,
    pub(crate) tasks: Vec<Task>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
pub(crate) struct Task {
    pub(crate) id: i64,
    pub(crate) state: String,
    pub(crate) provider: String,
    pub(crate) label: String,
    pub(crate) title: String,
    pub(crate) waiting_for: Option<String>,
    pub(crate) run_seconds: i64,
    pub(crate) tool_count: i64,
    pub(crate) note: Option<String>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
pub(crate) struct Failure {
    pub(crate) error: Option<String>,
}
