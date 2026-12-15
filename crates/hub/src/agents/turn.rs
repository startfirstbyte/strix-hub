use super::agy_config::{release_turn_rules, write_agy_rules};
use super::diagnostics::TurnReport;
use super::parse_denials;
use super::providers::claude;
use super::providers::{build_command, final_reply, parse_output, session_size, uses_codex_review};
use super::session::isolated_antigravity_session;
use super::{AgentEngine, AgentJob, Provider, TempMcpConfig, prompt, turn_mcp_path};
use super::{proctree, providers, runner};
use crate::hub::{Hub, insert_event, member_by_id};
use crate::permissions::RoomPermissionMode;
use anyhow::{Context, Result, bail};
use rusqlite::params;
use std::time::{Duration, Instant};
use tokio_util::sync::CancellationToken;

impl Hub {
    pub(super) fn set_agent_status(
        &self,
        member_id: i64,
        status: &str,
        pid: Option<u32>,
    ) -> Result<()> {
        self.conn().execute(
            "UPDATE members SET status = ?2, pid = ?3, last_seen_at = unixepoch() WHERE id = ?1 AND status != 'removed'",
            params![member_id, status, pid],
        )?;
        Ok(())
    }
}

impl Hub {
    pub(super) fn agent_event(&self, member_id: i64, text: &str) -> Result<()> {
        let conn = self.conn();
        let m = member_by_id(&conn, member_id)?;
        insert_event(&conn, m.room_id, text)?;
        Ok(())
    }
}

// Rules may contain credentials or entire commands. Log only their database IDs.
pub(super) fn rules_summary(job: &AgentJob) -> Vec<i64> {
    job.turn_rules.iter().map(|rule| rule.id).collect()
}

/// Run an agent turn. Return the final answer (if any), or error if the turn fails.
pub async fn run_agent_turn(
    hub: &Hub,
    eng: &AgentEngine,
    job: &AgentJob,
    cancel: CancellationToken,
) -> Result<Option<String>> {
    let started = Instant::now();
    let mut report = TurnReport::default();
    tracing::info!(target: super::LOG_TARGET, provider = job.provider.app(), "Agent turn started");
    let result = run_agent_turn_inner(hub, eng, job, cancel, &mut report).await;
    tracing::info!(target: super::LOG_TARGET,
        provider = job.provider.app(),
        outcome = report.outcome(result.is_ok()),
        elapsed_ms = started.elapsed().as_millis() as u64,
        pid = report.process.as_ref().and_then(|process| process.pid),
        exit_code = report
            .process
            .as_ref()
            .and_then(|process| process.status?.code()),
        exit_observed = report
            .process
            .as_ref()
            .is_some_and(|process| process.status.is_some()),
        "Agent turn finished"
    );
    result
}

async fn run_agent_turn_inner(
    hub: &Hub,
    eng: &AgentEngine,
    job: &AgentJob,
    cancel: CancellationToken,
    report: &mut TurnReport,
) -> Result<Option<String>> {
    // Stopped while waiting to start, for example because the room was deleted.
    if cancel.is_cancelled() {
        report.cancelled();
        bail!("Cancelled");
    }
    if !job.folder.is_dir() {
        bail!("Project folder {} does not exist", job.folder.display());
    }
    if job.permission_mode == Some(RoomPermissionMode::FullAccess) {
        if !job.can_write {
            bail!("Full access requires a writer");
        }
        if job.provider == Provider::Antigravity && isolated_antigravity_session(job).is_some() {
            bail!("Restart the isolated Antigravity session before enabling Full access");
        }
    }
    if job.permission_mode == Some(RoomPermissionMode::Auto) && job.provider == Provider::Claude {
        let verify = async {
            claude::verify_auto_profile(
                eng.claude
                    .as_deref()
                    .context("Could not find Claude Code")?,
                &job.folder,
            )
            .await
        };
        tokio::select! {
            biased;
            _ = cancel.cancelled() => {
                report.cancelled();
                bail!("Cancelled");
            },
            verified = tokio::time::timeout(Duration::from_secs(10), verify) => {
                verified.context("Timed out checking the provider's permission policy")??;
            }
        }
    }
    let isolated = job.permission_mode.is_some_and(|mode| {
        mode.uses_isolation(job.provider, isolated_antigravity_session(job).is_some())
    });
    #[cfg(not(windows))]
    if isolated {
        bail!("Antigravity isolation requires Windows.");
    }
    if isolated || uses_codex_review(job) {
        return providers::review_rpc::run(hub, eng, job, cancel, report).await;
    }
    // Pre-create the command (only paths are required); create the error so there are no files on the disk yet.
    let mcp_path = turn_mcp_path(&eng.claude_mcp, job.member_id);
    let cmd = build_command(job, eng, &mcp_path)?;
    // Its own configuration only lives in turn: it contains tokens and member_key. Guard lives to the end of
    // the function (or until future is removed) so the file is always deleted after the process has left.
    let _member_mcp = match job.provider {
        Provider::Claude => Some(TempMcpConfig::create(&eng.claude_mcp, mcp_path, job)?),
        Provider::Antigravity | Provider::Codex => None,
    };
    tracing::debug!(target: super::LOG_TARGET, rule_ids = ?rules_summary(job), "Loaded permission rules for turn");
    let written = write_agy_rules(hub, job);
    let mut started = false;
    let result = run_spawned(hub, eng, job, cmd, cancel, &mut started, report).await;
    release_turn_rules(hub, job, &written, started);
    result
}

/// Save the activity statistics of the current turn before `ActivityGuard` deletes the activity.
pub(super) struct SaveTaskActivityGuard<'a> {
    pub(super) hub: &'a Hub,
    pub(super) room_id: i64,
    pub(super) member_id: i64,
}

impl Drop for SaveTaskActivityGuard<'_> {
    fn drop(&mut self) {
        let turn = self
            .hub
            .active_turns
            .lock()
            .expect("active turns")
            .get(&self.member_id)
            .cloned();
        if let Some(turn) = turn {
            self.hub
                .record_turn_activity(self.room_id, self.member_id, &turn);
        }
    }
}

/// Open the process of the turn, wait for it to finish and process the results. `started` It's true when
/// The process is open.
async fn run_spawned(
    hub: &Hub,
    eng: &AgentEngine,
    job: &AgentJob,
    mut cmd: tokio::process::Command,
    cancel: CancellationToken,
    started: &mut bool,
    report: &mut TurnReport,
) -> Result<Option<String>> {
    // The start mark of the turn (here, as in SQLite's `unixepoch()`) to recognize the decisive tag in turn.
    let turn_started = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    // The `tree` is omitted (exit, overtime, Restart/Resume/exit, Hub off)
    // is the entire process tree of the next shutdown.
    let mut clock = hub.prompt_waits.track_turn(job.member_id);
    let mut launch = || {
        proctree::spawn(&mut cmd)
            .with_context(|| format!("Could not launch {}", job.provider.app()))
    };
    let (child, tree) = if job.permission_mode == Some(RoomPermissionMode::FullAccess) {
        hub.with_full_access_turn(job, launch)?
    } else {
        launch()?
    };
    *started = true;
    let process = report.spawned(&child);
    // Before the change of state: the interface shows that `working` has clean activity of this turn.
    // Any function that moves along the path (slow, error, overtime, stopped) activity
    // is also deleted; `_save_task_activity` releases before `_activity` so turn statistics are always recorded.
    let _activity = hub.begin_activity(job.member_id);
    let _save_task_activity = SaveTaskActivityGuard {
        hub,
        room_id: job.room_id,
        member_id: job.member_id,
    };
    hub.set_agent_status(job.member_id, "working", child.id())?;
    let on_line = |line: &[u8]| hub.note_agent_output(job.member_id, line);
    let input = prompt(job).into_bytes();
    let done = tokio::select! {
        biased;
        _ = cancel.cancelled() => {
            report.cancelled();
            bail!("Cancelled");
        },
        r = proctree::wait_provider_lines(child, tree, input, clock.expire_after(eng.timeout), on_line, process) => r?,
    };
    drop(clock);
    let memory = done.memory_note;
    let Some(out) = done.output else {
        report.timed_out();
        let mins = eng.timeout.as_secs() / 60;
        tracing::warn!(target: super::LOG_TARGET,
            timeout_secs = eng.timeout.as_secs(),
            memory_limited = memory.is_some(),
            "Agent turn timed out"
        );
        match memory {
            Some(note) => bail!("Turn stopped after the {mins}-minute timeout. {note}"),
            None => bail!("Turn stopped after the {mins}-minute timeout"),
        }
    };
    // The command is denied permission to become a request for the user to approve, even when the turn is successful.
    if job.provider == Provider::Claude {
        let denials = parse_denials(&out.stdout);
        if !denials.is_empty()
            && let Err(e) = hub.add_turn_denials(job.member_id, &denials, turn_started)
        {
            tracing::warn!(target: super::LOG_TARGET,
                "{}: could not create the permission request: {e}",
                job.label
            );
        }
    }
    let (error, session) =
        parse_output(job.provider, out.status.success(), &out.stdout, &out.stderr);
    if let Some(s) = session {
        hub.set_agent_session(job.member_id, &s)?;
    }
    if job.provider == Provider::Claude
        && let Some(window) = claude::context_window(&out.stdout)
        && let Err(e) = hub.conn().execute(
            "UPDATE members SET session_context_window = ?2
             WHERE id = ?1 AND model IS ?3 AND cli_session_id IS ?4",
            params![job.member_id, window, job.model, job.session],
        )
    {
        tracing::warn!(target: super::LOG_TARGET, "{}: could not save the context window: {e}", job.label);
    }
    if let Some(size) = session_size(hub, job, &out.stdout)
        && let Err(e) = hub.note_session_size(job.member_id, size)
    {
        tracing::warn!(target: super::LOG_TARGET, "{}: could not save the session size: {e}", job.label);
    }
    if error.is_some() {
        tracing::warn!(target: super::LOG_TARGET, exit_code = ?out.status.code(), "Provider returned a turn error");
    }
    match (error, memory) {
        (Some(e), Some(note)) => bail!("{}. {note}", runner::explain(&e)),
        (Some(e), None) => bail!("{}", runner::explain(&e)),
        (None, note) => {
            if let Some(note) = note {
                tracing::warn!(target: super::LOG_TARGET, "{}: {note}", job.label);
            }
            Ok(final_reply(job.provider, &out.stdout))
        }
    }
}
