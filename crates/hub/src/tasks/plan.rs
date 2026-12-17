use std::collections::{HashMap, HashSet, hash_map::Entry};

use anyhow::{Result, anyhow, bail};
use rusqlite::{Connection, OptionalExtension, params};

use super::{MAX_OPEN_TASKS, TaskSpec, assignment, status};
use crate::{
    agents::Provider,
    dependencies::has_cycle,
    harness::{
        HarnessProfile, ValidatedProfile,
        profiles::software::{self, SoftwareTask, verification},
    },
    hub::Hub,
    text,
};

#[derive(Clone)]
enum DepTarget {
    InBatch(usize),
    Existing(i64),
}

pub(super) struct PreparedTask {
    pub(super) pinned_member: Option<i64>,
    review: bool,
    pub(super) label_id: i64,
    ref_tag: String,
    pub(super) title: String,
    pub(super) brief: String,
    deps: Vec<DepTarget>,
}

/// Number of unfinished business (`done`/`cancelled` not counted) in the room.
fn count_open_tasks(conn: &Connection, room_id: i64) -> Result<usize> {
    let n: i64 = conn.query_row(
        "SELECT count(*) FROM tasks t JOIN plans p ON p.id = t.plan_id
         WHERE p.room_id = ?1 AND t.status NOT IN ('done', 'cancelled')",
        [room_id],
        |r| r.get(0),
    )?;
    Ok(n as usize)
}

fn select_pinned_member(
    members: &[assignment::Candidate],
    label_id: i64,
    provider: &str,
) -> Result<i64> {
    let wanted = Provider::parse(provider)?;
    members
        .iter()
        .filter(|member| member.provider == Some(wanted))
        .min_by_key(|member| (!member.labels.contains(&label_id), member.id))
        .map(|member| member.id)
        .ok_or_else(|| anyhow!("{provider} is not an active member of this room"))
}

fn assign_tasks(
    conn: &Connection,
    tasks: &[PreparedTask],
    members: &mut [assignment::Candidate],
) -> Result<Vec<i64>> {
    let mut assigned: Vec<_> = tasks.iter().map(|task| task.pinned_member).collect();
    for id in assigned.iter().flatten() {
        if let Some(member) = members.iter_mut().find(|member| member.id == *id) {
            member.open_tasks += 1;
        }
    }
    let mut stmt = conn.prepare("SELECT member_id FROM tasks WHERE id = ?1")?;
    while assigned.iter().any(Option::is_none) {
        let (index, task) = tasks
            .iter()
            .enumerate()
            .find(|(index, task)| {
                assigned[*index].is_none()
                    && task.deps.iter().all(|dep| match dep {
                        DepTarget::InBatch(index) => assigned[*index].is_some(),
                        DepTarget::Existing(_) => true,
                    })
            })
            .ok_or_else(|| anyhow!("Cannot assign tasks with a dependency cycle"))?;

        let mut authors = HashSet::new();
        if task.review {
            for dep in &task.deps {
                match dep {
                    DepTarget::InBatch(index) => authors.extend(assigned[*index]),
                    DepTarget::Existing(id) => {
                        authors.insert(stmt.query_row([id], |r| r.get(0))?);
                    }
                }
            }
        }

        // Preserve the existing fallback for labels that nobody in the room holds.
        let has_label_holder = members.iter().any(|m| m.labels.contains(&task.label_id));
        let member = members
            .iter_mut()
            .filter(|m| !has_label_holder || m.labels.contains(&task.label_id))
            .min_by_key(|m| (m.out_of_quota, assignment::rank(m, &authors)))
            .ok_or_else(|| anyhow!("No active member in this room"))?;
        assigned[index] = Some(member.id);
        member.open_tasks += 1;
    }
    assigned
        .into_iter()
        .map(|id| id.ok_or_else(|| anyhow!("Task has no assignee")))
        .collect()
}

fn prepare_task_specs(
    specs: &[TaskSpec],
    labels: &[(i64, String)],
    members: &[assignment::Candidate],
) -> Result<(Vec<PreparedTask>, HashMap<String, usize>)> {
    // Slide 1: title, ref, label, person (message in order of work).
    let mut ref_to_idx: HashMap<String, usize> = HashMap::new();
    let mut prepared: Vec<PreparedTask> = Vec::with_capacity(specs.len());
    for (idx, spec) in specs.iter().enumerate() {
        let title = spec.title.trim();
        if title.is_empty() {
            bail!("A task must have a title");
        }
        let ref_opt = spec
            .ref_id
            .as_deref()
            .map(str::trim)
            .filter(|r| !r.is_empty());
        if let Some(r) = ref_opt
            && ref_to_idx.insert(r.to_string(), idx).is_some()
        {
            bail!("Duplicate task reference \"{r}\"");
        }

        let raw_label = spec.label.trim();
        let Some((label_id, label_name)) = labels
            .iter()
            .find(|(_, name)| text::same_name(raw_label, name))
            .cloned()
        else {
            bail!("Unknown label \"{raw_label}\"");
        };

        let provider_opt = spec
            .provider
            .as_deref()
            .map(str::trim)
            .filter(|p| !p.is_empty());
        let pinned_member = provider_opt
            .map(|provider| select_pinned_member(members, label_id, provider))
            .transpose()?;

        prepared.push(PreparedTask {
            pinned_member,
            review: assignment::is_review(&label_name),
            label_id,
            ref_tag: ref_opt.unwrap_or(&label_name).to_string(),
            title: title.to_string(),
            brief: spec
                .brief
                .as_deref()
                .map(str::trim)
                .unwrap_or("")
                .to_string(),
            deps: Vec::new(),
        });
    }
    Ok((prepared, ref_to_idx))
}

fn resolve_task_dependencies(
    conn: &Connection,
    room_id: i64,
    specs: &[TaskSpec],
    ref_to_idx: &HashMap<String, usize>,
    prepared: &mut [PreparedTask],
) -> Result<Vec<Vec<usize>>> {
    // `ref` is in the preferred range over `#N`/`N` of availability.
    let mut batch_edges: Vec<Vec<usize>> = vec![Vec::new(); specs.len()];
    // Availability status is tracked by ID (None = Not in the room), each ID tracked once.
    let mut existing_cache: HashMap<i64, Option<String>> = HashMap::new();
    let mut existing_stmt = conn.prepare(
        "SELECT t.status FROM tasks t JOIN plans p ON p.id = t.plan_id
         WHERE t.id = ?1 AND p.room_id = ?2",
    )?;
    for (idx, (spec, task)) in specs.iter().zip(prepared.iter_mut()).enumerate() {
        let Some(after) = &spec.after else { continue };
        let mut seen_existing: HashSet<i64> = HashSet::new();
        for raw in after {
            let item = raw.trim();
            if item.is_empty() {
                continue;
            }
            if let Some(&dep_idx) = ref_to_idx.get(item) {
                if dep_idx == idx {
                    bail!("Task \"{}\" cannot depend on itself", task.title);
                }
                if !batch_edges[idx].contains(&dep_idx) {
                    batch_edges[idx].push(dep_idx);
                    task.deps.push(DepTarget::InBatch(dep_idx));
                }
            } else {
                let parsed = item
                    .strip_prefix('#')
                    .unwrap_or(item)
                    .parse::<i64>()
                    .map_err(|_| anyhow!("Dependency \"{item}\" does not exist in this room"))?;
                let status = match existing_cache.entry(parsed) {
                    Entry::Occupied(e) => e.into_mut(),
                    Entry::Vacant(e) => e.insert(
                        existing_stmt
                            .query_row(params![parsed, room_id], |r| r.get::<_, String>(0))
                            .optional()?,
                    ),
                };
                let Some(st) = status else {
                    bail!("Dependency \"{item}\" does not exist in this room");
                };
                if st == "cancelled" {
                    bail!("Dependency #{parsed} was cancelled");
                }
                if seen_existing.insert(parsed) {
                    task.deps.push(DepTarget::Existing(parsed));
                }
            }
        }
    }
    Ok(batch_edges)
}

/// Step 2: Check the workflow and break down the employee, dependency; don't write anything into the DB.
fn prepare_tasks(
    conn: &Connection,
    room_id: i64,
    specs: &[TaskSpec],
    members: &[assignment::Candidate],
) -> Result<(Vec<PreparedTask>, Vec<Vec<usize>>)> {
    let labels = conn
        .prepare("SELECT id, name FROM labels ORDER BY id")?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<Result<Vec<_>, _>>()?;
    let (mut prepared, ref_to_idx) = prepare_task_specs(specs, &labels, members)?;
    let batch_edges = resolve_task_dependencies(conn, room_id, specs, &ref_to_idx, &mut prepared)?;
    // Just check the edge of the cycle: the existing one exists, so there's no going back to the new one.
    if has_cycle(&batch_edges) {
        bail!("The task list contains a dependency cycle");
    }
    Ok((prepared, batch_edges))
}

/// Step 3: A transaction records the plans, tasks and dependencies and commits.
/// If the transaction is rollback, the DB remains unchanged.
fn insert_plan(
    conn: &Connection,
    room_id: i64,
    prepared: &[PreparedTask],
    assigned: Vec<i64>,
    profile: Option<&ValidatedProfile>,
    software_tasks: Option<&[SoftwareTask]>,
) -> Result<String> {
    let tx = conn.unchecked_transaction()?;
    tx.execute("INSERT INTO plans(room_id) VALUES (?1)", [room_id])?;
    let plan_id = tx.last_insert_rowid();
    if let Some(profile) = profile {
        profile.save(&tx, plan_id)?;
    }
    let mut task_ids = Vec::with_capacity(prepared.len());
    let mut summary_parts = Vec::with_capacity(prepared.len());
    for (index, (p, member_id)) in prepared.iter().zip(assigned).enumerate() {
        let software_step = software_tasks.map(|_| software::step_id(index));
        let step = software_step
            .as_deref()
            .or_else(|| profile.map(|_| p.ref_tag.as_str()));
        let tid = status::insert(&tx, plan_id, p, member_id, step)?;
        if let Some(spec) = software_tasks.and_then(|tasks| tasks.get(index)) {
            verification::save_criteria(&tx, tid, spec.criteria())?;
        }
        task_ids.push(tid);
        summary_parts.push(format!("#{tid} ({})", p.ref_tag));
    }
    for (idx, p) in prepared.iter().enumerate() {
        let tid = task_ids[idx];
        for dep in &p.deps {
            let dep_id = match dep {
                DepTarget::InBatch(didx) => task_ids[*didx],
                DepTarget::Existing(eid) => *eid,
            };
            tx.execute(
                "INSERT OR IGNORE INTO task_deps(task_id, depends_on) VALUES (?1, ?2)",
                params![tid, dep_id],
            )?;
        }
    }
    // Master opened by Strix: The Hub assigns the task when the Master's turn is over.
    tx.commit()?;
    Ok(format!("Created tasks {}", summary_parts.join(", ")))
}

impl Hub {
    /// Create a plan without a profile for internal callers and legacy tests.
    #[cfg(test)]
    pub(crate) fn create_tasks(&self, key: &str, specs: &[TaskSpec]) -> Result<String> {
        self.create_plan(key, specs, None, None)
    }

    pub(crate) fn create_profile_tasks(
        &self,
        key: &str,
        profile: &HarnessProfile,
    ) -> Result<String> {
        self.create_plan(key, &[], Some(profile), None)
    }

    pub(crate) fn create_software_tasks(
        &self,
        key: &str,
        tasks: &[SoftwareTask],
    ) -> Result<String> {
        let specs: Vec<_> = tasks.iter().map(SoftwareTask::task_spec).collect();
        self.create_plan(key, &specs, None, Some(tasks))
    }

    fn create_plan(
        &self,
        key: &str,
        specs: &[TaskSpec],
        profile: Option<&HarnessProfile>,
        software_tasks: Option<&[SoftwareTask]>,
    ) -> Result<String> {
        let m = self.member(key)?;
        if m.flow != "labels" {
            bail!("Tasks can only be created in label-based rooms");
        }
        if !m.is_master {
            bail!("Only the Master can create tasks");
        }
        if let Some(profile) = profile {
            software::validate_explicit_profile(profile)?;
        }
        // Hold the connection across validation, assignment and the atomic insert.
        let conn = self.conn();
        let validated = profile
            .map(|profile| ValidatedProfile::new(&conn, profile))
            .transpose()?;
        let expanded = validated.as_ref().map(ValidatedProfile::tasks);
        let specs = expanded.as_deref().unwrap_or(specs);
        if specs.is_empty() {
            bail!("Provide at least one task");
        }
        let open_count = count_open_tasks(&conn, m.room_id)?;
        if open_count + specs.len() > MAX_OPEN_TASKS {
            bail!(
                "The room has {open_count} unfinished tasks. At most {MAX_OPEN_TASKS} can be open at a time"
            );
        }
        let mut members = assignment::load_candidates(&conn, m.room_id, None)?;
        let (prepared, edges) = prepare_tasks(&conn, m.room_id, specs, &members)?;
        let software_profile = software_tasks
            .map(|tasks| software::profile(tasks, &edges))
            .transpose()?;
        let software_validated = software_profile
            .as_ref()
            .map(|profile| ValidatedProfile::new(&conn, profile))
            .transpose()?;
        let assigned = assign_tasks(&conn, &prepared, &mut members)?;
        insert_plan(
            &conn,
            m.room_id,
            &prepared,
            assigned,
            validated.as_ref().or(software_validated.as_ref()),
            software_tasks,
        )
    }
}
