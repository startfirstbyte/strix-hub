use std::collections::{BTreeMap, HashMap, HashSet};

use anyhow::{Context, Result, bail};
use rusqlite::Connection;

use super::{HarnessProfile, profile, registry};
use crate::{dependencies::has_cycle, tasks::TaskSpec, text};

pub(crate) struct ValidatedProfile<'a> {
    profile: &'a HarnessProfile,
    versions: BTreeMap<&'a str, u32>,
}

impl<'a> ValidatedProfile<'a> {
    pub(crate) fn new(conn: &Connection, profile: &'a HarnessProfile) -> Result<Self> {
        if profile.id.trim().is_empty() || profile.version == 0 {
            bail!("A harness profile needs an ID and a positive version");
        }
        let labels: Vec<String> = conn
            .prepare("SELECT name FROM labels")?
            .query_map([], |row| row.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        validate_steps(profile, &labels)?;
        let mut versions = BTreeMap::new();
        for step in &profile.steps {
            let mut seen = HashSet::new();
            for spec in &step.gates {
                if !seen.insert(spec.id.as_str()) {
                    bail!("Duplicate gate {} in step {}", spec.id, step.id);
                }
                if spec.timeout_secs == 0 {
                    bail!("Gate {} needs a positive timeout", spec.id);
                }
                let gate = registry::get(&spec.id)
                    .with_context(|| format!("Unknown gate {} in step {}", spec.id, step.id))?;
                gate.validate(&spec.params).with_context(|| {
                    format!(
                        "Invalid parameters for gate {} in step {}",
                        spec.id, step.id
                    )
                })?;
                versions.insert(spec.id.as_str(), gate.version());
            }
        }
        Ok(Self { profile, versions })
    }

    pub(crate) fn tasks(&self) -> Vec<TaskSpec> {
        self.profile
            .steps
            .iter()
            .map(profile::StepDef::task_spec)
            .collect()
    }

    pub(crate) fn step_id(&self, index: usize) -> Option<&str> {
        self.profile.steps.get(index).map(|step| step.id.as_str())
    }

    pub(crate) fn save(&self, conn: &Connection, plan_id: i64) -> Result<()> {
        profile::snapshot(conn, plan_id, self.profile, &self.versions)
    }
}

fn validate_steps(profile: &HarnessProfile, labels: &[String]) -> Result<()> {
    if !(1..=crate::tasks::MAX_OPEN_TASKS).contains(&profile.steps.len()) {
        bail!(
            "A harness profile must have between 1 and {} steps",
            crate::tasks::MAX_OPEN_TASKS
        );
    }
    let mut ids = HashMap::new();
    for (index, step) in profile.steps.iter().enumerate() {
        let id = step.id.as_str();
        if id.is_empty() || id.trim() != id || ids.insert(id, index).is_some() {
            bail!("Invalid or duplicate harness step ID {id:?}");
        }
        if !labels
            .iter()
            .any(|label| text::same_name(label, step.label.trim()))
        {
            bail!("Unknown label {} in step {id}", step.label);
        }
    }
    let mut edges = vec![Vec::new(); ids.len()];
    for (step, dependencies) in profile.steps.iter().zip(&mut edges) {
        for id in &step.after {
            let index = ids
                .get(id.as_str())
                .with_context(|| format!("Unknown dependency {id} in step {}", step.id))?;
            dependencies.push(*index);
        }
    }
    if has_cycle(&edges) {
        bail!("The harness profile contains a dependency cycle");
    }
    Ok(())
}
