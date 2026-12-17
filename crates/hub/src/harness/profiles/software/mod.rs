use anyhow::{Result, bail};
use rmcp::schemars;
use serde::Deserialize;
use serde_json::Value;

use crate::tasks::TaskSpec;

pub(in crate::harness) mod gates;
pub(crate) mod verification;
pub(crate) mod workflow;

use crate::harness::{
    HarnessProfile,
    profile::{GateSpec, OnStuck, StepDef, default_timeout},
};

#[derive(Debug, Clone, Deserialize, schemars::JsonSchema)]
pub(crate) struct SoftwareTask {
    #[serde(flatten)]
    pub(crate) task: TaskSpec,
    /// Light for narrow changes, standard for typical work, deep for complex work requiring independent review.
    #[serde(default)]
    level: Level,
    /// One non-blank acceptance criterion per entry. Evidence refers to entries by their 1-based position.
    #[serde(default)]
    done_when: Vec<String>,
}

#[derive(Debug, Default, Clone, Copy, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
enum Level {
    Light,
    #[default]
    Standard,
    Deep,
}

impl SoftwareTask {
    pub(crate) fn criteria(&self) -> &[String] {
        &self.done_when
    }

    pub(crate) fn task_spec(&self) -> TaskSpec {
        let mut task = self.task.clone();
        let guidance = match self.level {
            Level::Light => "Light verification. Address each acceptance criterion.",
            Level::Standard => {
                "Standard verification. Analyze the change and test the affected behavior."
            }
            Level::Deep => {
                "Deep verification. Identify the root cause and affected code, test the relevant cases, and submit evidence for independent review."
            }
        };
        let mut brief = format!(
            "{}\n\n{guidance}\n\nAcceptance criteria:",
            task.brief.as_deref().unwrap_or_default()
        );
        for (index, criterion) in self.done_when.iter().enumerate() {
            brief.push_str(&format!("\n{}. {}", index + 1, criterion.trim()));
        }
        brief.push_str("\nSubmit evidence for each criterion with hub_task_update (state done).");
        task.brief = Some(brief.trim().into());
        task
    }
}

pub(crate) fn validate_explicit_profile(profile: &HarnessProfile) -> Result<()> {
    if profile
        .steps
        .iter()
        .flat_map(|step| &step.gates)
        .any(|gate| {
            matches!(
                gate.id.as_str(),
                "evidence" | "independent_review" | "fix_rounds"
            )
        })
    {
        bail!(
            "The software verification gates require tasks with done_when. Submit a task list to use them."
        );
    }
    Ok(())
}

pub(crate) fn profile(tasks: &[SoftwareTask], edges: &[Vec<usize>]) -> Result<HarnessProfile> {
    let mut steps = Vec::with_capacity(tasks.len());
    for (index, (task, dependencies)) in tasks.iter().zip(edges).enumerate() {
        if task.done_when.is_empty()
            || task
                .done_when
                .iter()
                .any(|criterion| criterion.trim().is_empty())
        {
            bail!(
                "Task {:?} requires a non-empty done_when list with no blank criteria",
                task.task.title
            );
        }
        let mut gates = vec![gate("evidence", OnStuck::AskUser)];
        if matches!(task.level, Level::Deep) {
            gates.push(gate("independent_review", OnStuck::AskUser));
            gates.push(gate("fix_rounds", OnStuck::AskUser));
        }
        steps.push(StepDef {
            id: step_id(index),
            label: task.task.label.trim().into(),
            instructions: task.task.brief.clone().unwrap_or_default(),
            after: dependencies.iter().map(|index| step_id(*index)).collect(),
            gates,
        });
    }
    Ok(HarnessProfile {
        id: "software".into(),
        version: 1,
        steps,
    })
}

pub(crate) fn step_id(index: usize) -> String {
    format!("task-{}", index + 1)
}

fn gate(id: &str, on_stuck: OnStuck) -> GateSpec {
    GateSpec {
        id: id.into(),
        params: Value::Null,
        on_stuck,
        timeout_secs: default_timeout(),
    }
}
