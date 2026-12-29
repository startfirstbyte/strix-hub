//! Open SQLite, create or migrate the schema, and seed the default labels.

use std::path::Path;

use anyhow::{Context, Result};
use rusqlite::{Connection, params};

/// Complete schema from `db/schema.sql`.
pub(crate) const SCHEMA: &str = include_str!("../../../../db/schema.sql");

/// Current schema version, stored in `PRAGMA user_version`.
pub(crate) const SCHEMA_VERSION: i64 = 52;

/// Earliest schema version that can be upgraded in place.
const MIN_MIGRATABLE_VERSION: i64 = 5;

const TURN_USAGE_SQL: &str = include_str!("../../../../db/migrations/031_turn_usage.sql");

struct MigrationHook {
    run: fn(&rusqlite::Transaction<'_>) -> Result<()>,
    error_context: &'static str,
}

struct Migration {
    version: i64,
    sql: &'static str,
    /// Skip the SQL step when an older test fixture derived from `schema.sql`
    /// already includes the column introduced by this migration.
    skip_if_column: Option<(&'static str, &'static str)>,
    /// Optional Rust hook that runs inside the same transaction after the SQL step.
    after: Option<MigrationHook>,
}

/// Ordered schema migrations from `MIN_MIGRATABLE_VERSION` through `SCHEMA_VERSION`.
const MIGRATIONS: &[Migration] = &[
    // v5 to v6: attachments, Git branches, and pull requests.
    Migration {
        version: 6,
        sql: include_str!("../../../../db/migrations/006_git_files.sql"),
        skip_if_column: None,
        after: None,
    },
    // v6 to v7: agents launched by Strix.
    Migration {
        version: 7,
        sql: include_str!("../../../../db/migrations/007_launched_agents.sql"),
        skip_if_column: None,
        after: None,
    },
    // v7 to v8: agent permission approvals.
    Migration {
        version: 8,
        sql: include_str!("../../../../db/migrations/008_permissions.sql"),
        skip_if_column: None,
        after: None,
    },
    // v8 to v9: revoke bare tool permission rules, including PowerShell.
    Migration {
        version: 9,
        sql: include_str!("../../../../db/migrations/009_revoke_bare_tool_rules.sql"),
        skip_if_column: None,
        after: None,
    },
    // v9 to v10: revoke Always Allow rules for dangerous prefixes. Rust handles deletion.
    Migration {
        version: 10,
        sql: include_str!("../../../../db/migrations/010_revoke_risky_prefix_rules.sql"),
        skip_if_column: None,
        after: Some(MigrationHook {
            run: crate::permissions::revoke_risky_prefix_rules,
            error_context: "Could not revoke unsafe prefix permission rules",
        }),
    },
    // v10 to v11: role-scoped Always Allow rules.
    Migration {
        version: 11,
        sql: include_str!("../../../../db/migrations/011_role_scoped_rules.sql"),
        skip_if_column: Some(("permission_rules", "role_id")),
        after: None,
    },
    // v11 to v12: store wake errors separately from connection status.
    Migration {
        version: 12,
        sql: include_str!("../../../../db/migrations/012_wake_error.sql"),
        skip_if_column: Some(("members", "wake_error")),
        after: None,
    },
    // v12 to v13: idle terminal-window sessions sleep after listening without work.
    Migration {
        version: 13,
        sql: include_str!("../../../../db/migrations/013_idle_window.sql"),
        skip_if_column: Some(("members", "slept_at")),
        after: None,
    },
    // v13 to v14: remove the secretary member type and role.
    Migration {
        version: 14,
        sql: include_str!("../../../../db/migrations/014_remove_secretary.sql"),
        skip_if_column: None,
        after: None,
    },
    // v14 to v15: add the Master role.
    Migration {
        version: 15,
        sql: include_str!("../../../../db/migrations/015_master_role.sql"),
        skip_if_column: None,
        after: None,
    },
    // v15 to v16: add label-based task assignment (#63).
    Migration {
        version: 16,
        sql: include_str!("../../../../db/migrations/016_labels_tasks.sql"),
        skip_if_column: Some(("rooms", "flow")),
        after: None,
    },
    // v16 to v17: remove terminal-window agents joined by invite link and keep Strix-launched agents.
    Migration {
        version: 17,
        sql: include_str!("../../../../db/migrations/017_drop_window_members.sql"),
        skip_if_column: None,
        after: Some(MigrationHook {
            run: crate::hub::remove_window_members,
            error_context: "Could not remove legacy window members from their rooms",
        }),
    },
    // v17 to v18: record the result message of each task (#66).
    Migration {
        version: 18,
        sql: include_str!("../../../../db/migrations/018_task_result.sql"),
        skip_if_column: Some(("tasks", "result_msg_id")),
        after: None,
    },
    // v18 to v19: persist the measured context window across Hub restarts.
    Migration {
        version: 19,
        sql: include_str!("../../../../db/migrations/019_session_context_window.sql"),
        skip_if_column: Some(("members", "session_context_window")),
        after: None,
    },
    // v19 to v20: store per-room permission mode.
    Migration {
        version: 20,
        sql: include_str!("../../../../db/migrations/020_room_permission_mode.sql"),
        skip_if_column: Some(("rooms", "permission_mode")),
        after: None,
    },
    // v20 to v21: track pending Plan mode follow-up.
    Migration {
        version: 21,
        sql: include_str!("../../../../db/migrations/021_plan_follow_up.sql"),
        skip_if_column: Some(("rooms", "plan_follow_up_required")),
        after: None,
    },
    // v21 to v22: record permission request delivery state.
    Migration {
        version: 22,
        sql: include_str!("../../../../db/migrations/022_permission_delivery.sql"),
        skip_if_column: Some(("permission_requests", "delivery")),
        after: None,
    },
    // v22 to v23: associate permission requests with tasks.
    Migration {
        version: 23,
        sql: include_str!("../../../../db/migrations/023_permission_task.sql"),
        skip_if_column: Some(("permission_requests", "task_id")),
        after: None,
    },
    // v23 to v24: remove Plan permission mode from existing rooms and inbox entries.
    Migration {
        version: 24,
        sql: include_str!("../../../../db/migrations/024_remove_plan_mode.sql"),
        skip_if_column: None,
        after: None,
    },
    Migration {
        version: 25,
        sql: include_str!("../../../../db/migrations/025_task_stage_history.sql"),
        skip_if_column: Some(("task_stage_history", "stage")),
        after: None,
    },
    Migration {
        version: 26,
        sql: include_str!("../../../../db/migrations/026_assignment_quota.sql"),
        skip_if_column: Some(("members", "quota_until")),
        after: None,
    },
    Migration {
        version: 27,
        sql: include_str!("../../../../db/migrations/027_task_quota_failures.sql"),
        skip_if_column: None,
        after: None,
    },
    Migration {
        version: 28,
        sql: include_str!("../../../../db/migrations/028_turn_read_mark.sql"),
        skip_if_column: Some(("inbox", "turn_read_mark")),
        after: None,
    },
    Migration {
        version: 29,
        sql: include_str!("../../../../db/migrations/029_harness.sql"),
        skip_if_column: Some(("tasks", "step_id")),
        after: None,
    },
    Migration {
        version: 30,
        sql: include_str!("../../../../db/migrations/030_software_checks.sql"),
        skip_if_column: Some(("software_task_checks", "criteria")),
        after: None,
    },
    Migration {
        version: 31,
        sql: TURN_USAGE_SQL,
        skip_if_column: Some(("turn_usage", "id")),
        after: None,
    },
    Migration {
        version: 32,
        sql: include_str!("../../../../db/migrations/032_linked_attachments.sql"),
        skip_if_column: Some(("attachments", "linked")),
        after: Some(MigrationHook {
            run: ensure_turn_usage,
            error_context: "Could not restore the turn usage schema",
        }),
    },
    Migration {
        version: 33,
        sql: include_str!("../../../../db/migrations/033_room_digests.sql"),
        skip_if_column: Some(("room_digests", "through_msg_id")),
        after: None,
    },
    Migration {
        version: 34,
        sql: include_str!("../../../../db/migrations/034_member_handoffs.sql"),
        skip_if_column: Some(("member_handoffs", "through_msg_id")),
        after: None,
    },
    Migration {
        version: 35,
        sql: include_str!("../../../../db/migrations/035_turn_model_usage.sql"),
        skip_if_column: Some(("turn_model_usage", "turn_id")),
        after: None,
    },
    // v35 to v36: Skills library.
    Migration {
        version: 36,
        sql: include_str!("../../../../db/migrations/036_skills.sql"),
        skip_if_column: Some(("skill_revisions", "instructions")),
        after: None,
    },
    // v36 to v37: skills the user turns on, a "When to use" description, and skills used by replies.
    Migration {
        version: 37,
        sql: include_str!("../../../../db/migrations/037_agent_chosen_skills.sql"),
        skip_if_column: Some(("message_skills", "message_id")),
        after: None,
    },
    // v37 to v38: skills an agent proposed.
    Migration {
        version: 38,
        sql: include_str!("../../../../db/migrations/038_proposed_skills.sql"),
        skip_if_column: Some(("skills", "proposed_by")),
        after: None,
    },
    // v38 to v39: reference documents of a skill revision, and those a reply used.
    Migration {
        version: 39,
        sql: include_str!("../../../../db/migrations/039_skill_documents.sql"),
        skip_if_column: Some(("skill_revision_files", "sha256")),
        after: None,
    },
    // v39 to v40: scripts bundled in a skill revision.
    Migration {
        version: 40,
        sql: include_str!("../../../../db/migrations/040_skill_scripts.sql"),
        skip_if_column: Some(("skill_revision_files", "kind")),
        after: None,
    },
    // v40 to v41: remove the roles room flow, its columns and the legacy tables nothing reads.
    Migration {
        version: 41,
        sql: include_str!("../../../../db/migrations/041_remove_roles_flow.sql"),
        skip_if_column: None,
        after: None,
    },
    // v41 to v42: skill scripts the user always allows in a project.
    Migration {
        version: 42,
        sql: include_str!("../../../../db/migrations/042_skill_script_trust.sql"),
        skip_if_column: Some(("skill_script_trusts", "sha256")),
        after: None,
    },
    // v42 to v43: drop unused legacy columns and the unused app_connections table.
    Migration {
        version: 43,
        sql: include_str!("../../../../db/migrations/043_drop_unused_columns.sql"),
        skip_if_column: None,
        after: None,
    },
    // v43 to v44: move Manual and Accept edits rooms to Auto and reset isolated sessions.
    Migration {
        version: 44,
        sql: include_str!("../../../../db/migrations/044_retire_legacy_permission_modes.sql"),
        skip_if_column: None,
        after: None,
    },
    // v44 to v45: bounded task retries and extra review rounds.
    Migration {
        version: 45,
        sql: include_str!("../../../../db/migrations/045_task_retries_and_review_rounds.sql"),
        skip_if_column: None,
        after: None,
    },
    // v45 to v46: index message references and hourly turn-limit lookups.
    Migration {
        version: 46,
        sql: include_str!("../../../../db/migrations/046_index_message_references.sql"),
        skip_if_column: None,
        after: None,
    },
    // v46 to v47: remember who ran a task that moved when its assignee left.
    Migration {
        version: 47,
        sql: include_str!("../../../../db/migrations/047_task_handoff.sql"),
        skip_if_column: Some(("tasks", "handed_off_from")),
        after: None,
    },
    // v47 to v48: what a Master handoff on a usage limit needs to remember.
    Migration {
        version: 48,
        sql: include_str!("../../../../db/migrations/048_master_handoff.sql"),
        skip_if_column: Some(("members", "exhausted_until")),
        after: None,
    },
    // v48 to v49: a room can work in its own Git worktree.
    Migration {
        version: 49,
        sql: include_str!("../../../../db/migrations/049_room_worktree.sql"),
        skip_if_column: Some(("rooms", "worktree_start")),
        after: None,
    },
    // v49 to v50: tell an answer run's reply apart from a turn's reply.
    Migration {
        version: 50,
        sql: include_str!("../../../../db/migrations/050_answer_run.sql"),
        skip_if_column: Some(("messages", "from_answer_run")),
        after: None,
    },
    Migration {
        version: 51,
        sql: include_str!("../../../../db/migrations/051_mcp_servers.sql"),
        skip_if_column: None,
        after: None,
    },
    // v51 to v52: MCP servers that agents propose.
    Migration {
        version: 52,
        sql: include_str!("../../../../db/migrations/052_mcp_proposals.sql"),
        skip_if_column: None,
        after: None,
    },
];

pub fn open(path: &Path) -> Result<Connection> {
    let conn =
        Connection::open(path).with_context(|| format!("Could not open {}", path.display()))?;
    prepare(conn)
}

pub fn open_in_memory() -> Result<Connection> {
    prepare(Connection::open_in_memory()?)
}

fn has_column(conn: &Connection, table: &str, column: &str) -> Result<bool> {
    Ok(conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info(?1) WHERE name = ?2)",
        params![table, column],
        |r| r.get(0),
    )?)
}

fn ensure_turn_usage(tx: &rusqlite::Transaction<'_>) -> Result<()> {
    // Early project-file builds used version 31 for linked attachments.
    if !has_column(tx, "turn_usage", "id")? {
        tx.execute_batch(TURN_USAGE_SQL)?;
    }
    Ok(())
}

fn apply_migration(conn: &Connection, migration: &Migration) -> Result<()> {
    let already_applied = match migration.skip_if_column {
        Some((table, column)) => has_column(conn, table, column)?,
        None => false,
    };
    let tx = conn.unchecked_transaction()?;
    if !already_applied {
        tx.execute_batch(migration.sql)
            .with_context(|| format!("Could not upgrade the schema to v{}", migration.version))?;
    }
    if let Some(hook) = &migration.after {
        (hook.run)(&tx).context(hook.error_context)?;
    }
    tx.pragma_update(None, "user_version", migration.version)?;
    tx.commit()
        .with_context(|| format!("Could not upgrade the schema to v{}", migration.version))?;
    Ok(())
}

fn run_migrations(conn: &Connection, from_version: i64, to_version: i64) -> Result<()> {
    for migration in MIGRATIONS {
        if migration.version <= from_version || migration.version > to_version {
            continue;
        }
        apply_migration(conn, migration)?;
    }
    Ok(())
}

fn prepare(conn: Connection) -> Result<Connection> {
    conn.pragma_update(None, "foreign_keys", "ON")?;
    conn.pragma_update(None, "busy_timeout", 5000)?;
    // Per-connection setting; SQLite resets it to FULL on reopen unless set here.
    conn.pragma_update(None, "synchronous", "NORMAL")?;
    // Record whether the task assignment upgrade needs to run.
    crate::tasks::prepare_task_state(&conn)?;
    let version: i64 = conn.pragma_query_value(None, "user_version", |r| r.get(0))?;
    if version == 0 {
        conn.execute_batch(SCHEMA)
            .context("Could not create the schema")?;
        conn.pragma_update(None, "user_version", SCHEMA_VERSION)?;
        seed_labels(&conn)?;
    } else if (MIN_MIGRATABLE_VERSION..SCHEMA_VERSION).contains(&version) {
        run_migrations(&conn, version, SCHEMA_VERSION)?;
        seed_labels(&conn)?;
    } else if version != SCHEMA_VERSION {
        anyhow::bail!(
            "Database is at schema version {version}. This release requires {SCHEMA_VERSION} and has no migration from that version"
        );
    } else {
        seed_labels(&conn)?;
    }
    crate::agents::mark_interrupted_turns(&conn)?;
    Ok(conn)
}

mod seeds;
use seeds::*;
#[cfg(test)]
mod tests;
