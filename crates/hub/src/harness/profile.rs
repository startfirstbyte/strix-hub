use std::collections::BTreeMap;

use rmcp::schemars;
use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};

use crate::tasks::TaskSpec;

#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct HarnessProfile {
    pub(super) id: String,
    pub(super) version: u32,
    pub(super) steps: Vec<StepDef>,
}

#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct StepDef {
    pub(super) id: String,
    pub(super) label: String,
    pub(super) instructions: String,
    #[serde(default)]
    pub(super) after: Vec<String>,
    #[serde(default)]
    pub(super) gates: Vec<GateSpec>,
}

impl StepDef {
    pub(super) fn task_spec(&self) -> TaskSpec {
        TaskSpec {
            ref_id: Some(self.id.clone()),
            label: self.label.clone(),
            provider: None,
            title: self.id.clone(),
            brief: Some(self.instructions.clone()),
            after: Some(self.after.clone()),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct GateSpec {
    pub(super) id: String,
    #[serde(default)]
    pub(super) params: serde_json::Value,
    #[serde(default)]
    pub(super) on_stuck: OnStuck,
    /// Seconds from the first continuous wait. Defaults to one hour.
    #[serde(default = "default_timeout")]
    pub(super) timeout_secs: u32,
}

pub(super) const fn default_timeout() -> u32 {
    3600
}

#[derive(Debug, Default, Clone, Copy, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub(super) enum OnStuck {
    #[default]
    AskUser,
    AllowSelfCheck,
}

pub(super) fn snapshot(
    conn: &Connection,
    plan_id: i64,
    profile: &HarnessProfile,
    versions: &BTreeMap<&str, u32>,
) -> anyhow::Result<()> {
    conn.execute(
        "INSERT INTO plan_harness(plan_id, profile_id, profile_version, profile_json)
         VALUES (?1, ?2, ?3, ?4)",
        params![
            plan_id,
            profile.id,
            profile.version,
            serde_json::to_string(profile)?
        ],
    )?;
    for (id, version) in versions {
        conn.execute(
            "INSERT INTO plan_gate_versions(plan_id, gate_id, version) VALUES (?1, ?2, ?3)",
            params![plan_id, id, version],
        )?;
    }
    Ok(())
}
