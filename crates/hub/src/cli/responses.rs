use serde::{Deserialize, Serialize};

#[derive(Default, Deserialize)]
#[serde(default)]
pub struct Room {
    pub code: String,
    pub name: String,
    pub project: Option<String>,
    pub mode: String,
    pub flow: Option<String>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
pub struct Details {
    pub room: Option<Room>,
    pub members: Vec<Member>,
    pub handoffs: Vec<Handoff>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
pub struct Member {
    pub id: i64,
    pub label: String,
    pub asleep: bool,
    pub status: String,
    pub labels: Vec<Label>,
    pub master: bool,
    pub role: Option<String>,
    pub branch: Option<String>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
pub struct Handoff {
    pub status: String,
    pub id: i64,
    pub from: Option<String>,
    pub to_role: String,
    pub brief: String,
}

#[derive(Default, Deserialize)]
#[serde(default)]
pub struct Posted {
    pub id: i64,
}

#[derive(Default, Deserialize)]
#[serde(default)]
pub struct Label {
    pub id: i64,
    pub name: String,
    pub writes_code: bool,
    pub builtin: Option<bool>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
pub struct Permission {
    pub status: String,
    pub id: i64,
    pub from: Option<String>,
    pub role: Option<String>,
    pub command: String,
    pub dangerous: bool,
    pub rule: String,
}

#[derive(Default, Deserialize)]
#[serde(default)]
pub struct Linked {
    pub linked: String,
}

#[derive(Default, Deserialize)]
#[serde(default)]
pub struct File {
    pub id: i64,
    pub path: String,
    pub bytes: i64,
    pub from: Option<String>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
pub struct Canvas {
    pub pages: Vec<Page>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
pub struct Page {
    pub name: String,
    pub boards: Vec<Board>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
pub struct Board {
    pub file: String,
}

#[derive(Default, Deserialize)]
#[serde(default)]
pub struct Environment {
    pub warning: Option<String>,
    pub folder: Option<String>,
    pub git: Option<Git>,
    pub agents_connected: i64,
    pub agents: i64,
    pub context: Context,
    pub members: Vec<Member>,
    pub prs: Vec<PullRequest>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
pub struct Git {
    pub branch: Option<String>,
    pub ahead: i64,
    pub behind: i64,
    pub dirty: i64,
    pub repo: Option<String>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
pub struct Context {
    pub used: i64,
    pub budget: i64,
}

#[derive(Default, Deserialize)]
#[serde(default)]
pub struct PullRequest {
    pub checks: String,
    pub failing: String,
    pub number: i64,
    pub state: String,
    pub title: String,
    pub additions: i64,
    pub deletions: i64,
    pub review: String,
    pub conflict: bool,
}

#[derive(Default, Deserialize)]
#[serde(default)]
pub struct Message {
    pub id: i64,
    pub role: Option<String>,
    pub kind: String,
    pub from: String,
    pub body: String,
}

#[derive(Default, Deserialize)]
#[serde(default)]
pub struct Defaults {
    pub providers: Vec<Provider>,
}

#[derive(Default, Deserialize, Serialize)]
#[serde(default)]
pub struct Provider {
    pub enabled: bool,
    // Forward provider settings that the CLI does not interpret.
    #[serde(flatten)]
    pub extra: serde_json::Map<String, serde_json::Value>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
pub struct Plan {
    pub id: i64,
    pub tasks: Vec<Task>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
pub struct Task {
    pub id: i64,
    pub state: String,
    pub provider: String,
    pub label: String,
    pub title: String,
    pub waiting_for: Option<String>,
    pub run_seconds: i64,
    pub tool_count: i64,
    pub note: Option<String>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
pub struct Failure {
    pub error: Option<String>,
}
