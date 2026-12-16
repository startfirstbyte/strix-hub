use std::collections::{HashMap, HashSet, hash_map::Entry};

use anyhow::{Result, anyhow, bail};
use rusqlite::{Connection, OptionalExtension, params};

use super::{MAX_OPEN_TASKS, TaskSpec, status};
use crate::{agents::Provider, hub::Hub, text};

#[derive(Clone)]
enum DepTarget {
    InBatch(usize),
    Existing(i64),
}

pub(super) struct PreparedTask {
    pub(super) member_id: i64,
    pub(super) label_id: i64,
    ref_tag: String,
    pub(super) title: String,
    pub(super) brief: String,
    deps: Vec<DepTarget>,
}

/// Check the cycles in the graph depending on the internal of a job creation cycle.
fn has_cycle(deps: &[Vec<usize>]) -> bool {
    // 0 is not yet visited, 1 is visiting, 2 is done.
    fn visit(u: usize, deps: &[Vec<usize>], state: &mut [u8]) -> bool {
        state[u] = 1;
        for &v in &deps[u] {
            if state[v] == 1 || (state[v] == 0 && visit(v, deps, state)) {
                return true;
            }
        }
        state[u] = 2;
        false
    }
    let mut state = vec![0u8; deps.len()];
    (0..deps.len()).any(|i| state[i] == 0 && visit(i, deps, &mut state))
}

/// Active (non-observer) members of the room, accompanied by holding labels.
struct TaskCandidate {
    id: i64,
    provider: Option<Provider>,
    is_master: bool,
    label_ids: Vec<i64>,
}

/// Room data needed to sort out a job creation process: labels and candidate members.
struct TaskRoom {
    labels: Vec<(i64, String)>,
    members: Vec<TaskCandidate>,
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

/// Step 1: upload the labels and the candidate members (tick their labels, one query for the whole room).
fn load_task_room(conn: &Connection, room_id: i64) -> Result<TaskRoom> {
    let labels: Vec<(i64, String)> = conn
        .prepare("SELECT id, name FROM labels ORDER BY id ASC")?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<Result<_, _>>()?;

    let mut members: Vec<TaskCandidate> = conn
        .prepare(
            "SELECT mb.id, mb.app, r.master_member_id IS mb.id
             FROM members mb JOIN rooms r ON r.id = mb.room_id
             WHERE mb.room_id = ?1 AND mb.status != 'removed' AND mb.observer = 0
             ORDER BY mb.id ASC",
        )?
        .query_map([room_id], |r| {
            Ok(TaskCandidate {
                id: r.get(0)?,
                provider: Provider::parse(&r.get::<_, String>(1)?).ok(),
                is_master: r.get(2)?,
                label_ids: Vec::new(),
            })
        })?
        .collect::<Result<_, _>>()?;

    let member_labels: Vec<(i64, i64)> = conn
        .prepare(
            "SELECT ml.member_id, ml.label_id FROM member_labels ml
             JOIN members mb ON mb.id = ml.member_id
             WHERE mb.room_id = ?1 AND mb.status != 'removed' AND mb.observer = 0",
        )?
        .query_map([room_id], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<Result<_, _>>()?;
    for (member_id, label_id) in member_labels {
        if let Some(c) = members.iter_mut().find(|c| c.id == member_id) {
            c.label_ids.push(label_id);
        }
    }
    Ok(TaskRoom { labels, members })
}

fn select_task_member(room: &TaskRoom, label_id: i64, provider_opt: Option<&str>) -> Result<i64> {
    if let Some(p_str) = provider_opt {
        let wanted = Provider::parse(p_str)?;
        let of_provider = || room.members.iter().filter(|c| c.provider == Some(wanted));
        return of_provider()
            .find(|c| c.label_ids.contains(&label_id))
            .or_else(|| of_provider().next())
            .map(|c| c.id)
            .ok_or_else(|| anyhow!("{p_str} is not an active member of this room"));
    }
    let matches: Vec<&TaskCandidate> = room
        .members
        .iter()
        .filter(|c| c.label_ids.contains(&label_id))
        .collect();
    if matches.is_empty() {
        room.members
            .iter()
            .find(|c| !c.is_master)
            .or_else(|| room.members.first())
            .map(|c| c.id)
            .ok_or_else(|| anyhow!("No active member in this room"))
    } else {
        Ok(matches
            .iter()
            .find(|c| !c.is_master)
            .unwrap_or(&matches[0])
            .id)
    }
}

fn prepare_task_specs(
    specs: &[TaskSpec],
    room: &TaskRoom,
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
        let Some((label_id, label_name)) = room
            .labels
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
        let member_id = select_task_member(room, label_id, provider_opt)?;

        prepared.push(PreparedTask {
            member_id,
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
    room: &TaskRoom,
) -> Result<Vec<PreparedTask>> {
    let (mut prepared, ref_to_idx) = prepare_task_specs(specs, room)?;
    let batch_edges = resolve_task_dependencies(conn, room_id, specs, &ref_to_idx, &mut prepared)?;
    // Just check the edge of the cycle: the existing one exists, so there's no going back to the new one.
    if has_cycle(&batch_edges) {
        bail!("The task list contains a dependency cycle");
    }
    Ok(prepared)
}

/// Step 3: A transaction records the plans, tasks and dependencies and commits.
/// If the transaction is rollback, the DB remains unchanged.
fn insert_plan(conn: &Connection, room_id: i64, prepared: &[PreparedTask]) -> Result<String> {
    let tx = conn.unchecked_transaction()?;
    tx.execute("INSERT INTO plans(room_id) VALUES (?1)", [room_id])?;
    let plan_id = tx.last_insert_rowid();
    let mut task_ids = Vec::with_capacity(prepared.len());
    let mut summary_parts = Vec::with_capacity(prepared.len());
    for p in prepared {
        let tid = status::insert(&tx, plan_id, p)?;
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
    /// MCP tool `hub_tasks`: Master creates a plan consisting of one or more labelled tasks.
    pub(crate) fn create_tasks(&self, key: &str, specs: &[TaskSpec]) -> Result<String> {
        let m = self.member(key)?;
        if m.flow != "labels" {
            bail!("Tasks can only be created in label-based rooms");
        }
        if !m.is_master {
            bail!("Only the Master can create tasks");
        }
        if specs.is_empty() {
            bail!("Provide at least one task");
        }
        // Once hold the DB key for all three steps: check and write uninterrupted.
        let conn = self.conn();
        let open_count = count_open_tasks(&conn, m.room_id)?;
        if open_count + specs.len() > MAX_OPEN_TASKS {
            bail!(
                "The room has {open_count} unfinished tasks. At most {MAX_OPEN_TASKS} can be open at a time"
            );
        }
        let room = load_task_room(&conn, m.room_id)?;
        let prepared = prepare_tasks(&conn, m.room_id, specs, &room)?;
        insert_plan(&conn, m.room_id, &prepared)
    }
}
