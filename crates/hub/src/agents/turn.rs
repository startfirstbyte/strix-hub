use super::agy_config::release_turn_rules;
use super::diagnostics::TurnReport;
use super::providers::codex::MountPoints;
use super::providers::{build_command, final_reply, parse_output, reported_session, session_size};
use super::turn_usage::{TurnEnd, TurnUsageRow};
use super::{AgentEngine, AgentJob, prompt, turn_mcp_path};
use super::{proctree, providers, runner};
use crate::hub::MemberStatus;
use crate::hub::{Hub, insert_event, member_by_id};
use crate::permissions::RoomPermissionMode;
use anyhow::{Context, Result, bail};
use rusqlite::params;
use std::sync::Arc;
use std::time::Instant;
use tokio_util::sync::CancellationToken;

impl Hub {
    pub(super) fn set_agent_status(
        &self,
        member_id: i64,
        status: MemberStatus,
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

impl Hub {
    /// The CLI session the member's next turn resumes.
    pub(super) fn saved_session(&self, member_id: i64) -> Result<Option<String>> {
        Ok(self.conn().query_row(
            "SELECT cli_session_id FROM members WHERE id = ?1",
            [member_id],
            |row| row.get(0),
        )?)
    }

    /// Measure the session of a turn that was stopped or timed out, so that stops do not delay the
    /// switch to a new session. Nothing is saved once the member has another session.
    pub(super) fn note_stopped_session_size(&self, job: &AgentJob, session: Option<&str>) {
        let Some(session) = session else {
            return;
        };
        let job = AgentJob {
            session: Some(session.to_owned()),
            ..job.clone()
        };
        if let Some(size) = session_size(self, &job, &[])
            && let Err(error) = self.note_session_size_if_current(job.member_id, session, size)
        {
            tracing::warn!(target: super::LOG_TARGET,
                room = job.room_id,
                member = job.member_id,
                %error,
                "Could not save the session size of a stopped turn",
            );
        }
    }
}

// Rules may contain credentials or entire commands. Log only their database IDs.
pub(super) fn rules_summary(job: &AgentJob) -> Vec<i64> {
    job.turn_rules.iter().map(|rule| rule.id).collect()
}

/// Run an agent turn. Return the final answer (if any), or error if the turn fails.
pub(crate) async fn run_agent_turn(
    hub: &Arc<Hub>,
    eng: &AgentEngine,
    job: &AgentJob,
    cancel: CancellationToken,
) -> Result<Option<String>> {
    let started = Instant::now();
    let mut report = TurnReport::default();
    tracing::info!(target: super::LOG_TARGET, provider = job.provider.app(), "Agent turn started");
    let mount_points = MountPoints::missing_before(job);
    let result = run_agent_turn_inner(hub, eng, job, cancel, &mut report).await;
    if result.is_err() {
        mount_points.remove_leftovers(job);
    }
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
    hub: &Arc<Hub>,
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
    if job.permission_mode == Some(RoomPermissionMode::FullAccess) && !job.can_write {
        bail!("Full access requires a writer");
    }
    let adapter = match providers::prepare_turn(job, eng, &cancel, report).await {
        Ok(adapter) => adapter,
        // For example, Claude Code cannot verify its read profile with an API key.
        Err(error)
            if !cancel.is_cancelled() && hub.write_instead_of_reading_first(job.member_id) =>
        {
            tracing::warn!(target: super::LOG_TARGET, room = job.room_id, member = job.member_id,
                %error, "Cannot read first, so the request runs as a write turn");
            return Ok(None);
        }
        Err(error) => return Err(error),
    };
    if let Some(adapter) = adapter {
        let mut usage = TurnUsageRow::begin(hub, job);
        // The adapter reports no token figures yet; the row still records how the run ended.
        let result = providers::review_rpc::run(adapter, hub, eng, job, cancel, report).await;
        usage.finish(
            if result.is_ok() {
                TurnEnd::Ok
            } else {
                TurnEnd::Error
            },
            &[],
        );
        return result;
    }
    // Pre-create the command (only paths are required); create the error so there are no files on the disk yet.
    let mcp_path = turn_mcp_path(&eng.claude_mcp, job.member_id);
    let cmd = build_command(job, eng, &mcp_path)?;
    // Its own configuration only lives in turn: it contains tokens and member_key. Guard lives to the end of
    // the function (or until future is removed) so the file is always deleted after the process has left.
    let _member_mcp = providers::member_mcp(job, eng, mcp_path)?;
    tracing::debug!(target: super::LOG_TARGET, rule_ids = ?rules_summary(job), "Loaded permission rules for turn");
    let written = providers::write_turn_rules(hub, job);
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
        let turn = crate::lock_or_recover(&self.hub.active_turns, "active_turns")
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
    let mut usage = TurnUsageRow::begin(hub, job);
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
    hub.set_agent_status(job.member_id, MemberStatus::Working, child.id())?;
    let mut session = job.session.clone();
    let on_line = |line: &[u8]| {
        hub.note_agent_output(job.member_id, line);
        // Save a first session now: a stopped turn never reaches the end that reports it again.
        if session.is_none() {
            session = reported_session(job.provider, line);
            if let Some(id) = &session
                && let Err(error) = hub.save_turn_session(job.member_id, id, &cancel)
            {
                tracing::warn!(target: super::LOG_TARGET, member = job.member_id, %error, "Could not save the session of a running turn");
            }
        }
    };
    let input = prompt(job).into_bytes();
    let stop = async {
        tokio::select! {
            biased;
            () = cancel.cancelled() => {}
            () = clock.expire_after(eng.timeout) => {}
        }
    };
    let done = proctree::wait_provider_lines(child, tree, input, stop, on_line, process).await?;
    drop(clock);
    if cancel.is_cancelled() {
        report.cancelled();
        usage.finish(TurnEnd::Stopped, &[]);
        hub.note_stopped_session_size(job, session.as_deref());
        bail!("Cancelled");
    }
    let (out, memory) = match completed_output(done, eng, report) {
        Ok(finished) => finished,
        Err(e) => {
            usage.finish(TurnEnd::TimedOut, &[]);
            hub.note_stopped_session_size(job, session.as_deref());
            return Err(e);
        }
    };
    save_turn_denials(hub, job, &out.stdout, turn_started);
    let (error, session) =
        parse_output(job.provider, out.status.success(), &out.stdout, &out.stderr);
    let end = if error.is_some() {
        TurnEnd::Error
    } else {
        TurnEnd::Ok
    };
    usage.finish(end, &out.stdout);
    save_session_details(hub, job, session, &out.stdout, &cancel)?;
    provider_reply(job, &out, error, memory)
}

fn completed_output(
    done: proctree::Finished,
    eng: &AgentEngine,
    report: &mut TurnReport,
) -> Result<(std::process::Output, Option<String>)> {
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
    Ok((out, memory))
}

fn save_turn_denials(hub: &Hub, job: &AgentJob, stdout: &[u8], turn_started: i64) {
    // The command is denied permission to become a request for the user to approve, even when the turn is successful.
    let denials = job.provider.denials(stdout);
    if !denials.is_empty()
        && let Err(e) = hub.add_turn_denials(job.member_id, &denials, turn_started)
    {
        tracing::warn!(target: super::LOG_TARGET,
            "{}: could not create the permission request: {e}",
            job.label
        );
    }
}

fn save_session_details(
    hub: &Hub,
    job: &AgentJob,
    session: Option<String>,
    stdout: &[u8],
    cancel: &CancellationToken,
) -> Result<()> {
    // Match the session that started this turn before storing a replacement ID.
    if let Some(window) = job.provider.context_window(stdout)
        && let Err(e) = hub.conn().execute(
            "UPDATE members SET session_context_window = ?2
             WHERE id = ?1 AND model IS ?3 AND cli_session_id IS ?4",
            params![job.member_id, window, job.model, job.session],
        )
    {
        tracing::warn!(target: super::LOG_TARGET, "{}: could not save the context window: {e}", job.label);
    }
    if let Some(s) = &session {
        hub.save_turn_session(job.member_id, s, cancel)?;
    }
    if let Some(session) = session.as_ref().or(job.session.as_ref())
        && let Some(size) = session_size(hub, job, stdout)
        && let Err(e) = hub.note_session_size_if_current(job.member_id, session, size)
    {
        tracing::warn!(target: super::LOG_TARGET, "{}: could not save the session size: {e}", job.label);
    }
    Ok(())
}

fn provider_reply(
    job: &AgentJob,
    out: &std::process::Output,
    error: Option<String>,
    memory: Option<String>,
) -> Result<Option<String>> {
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agents::Provider;

    #[test]
    fn first_turn_saves_the_window_when_it_also_sets_a_session_id() {
        let hub = Hub::new(crate::db::open_in_memory().unwrap());
        let folder = tempfile::tempdir().unwrap();
        let room = hub
            .create_room("", "Work", folder.path().to_str(), "review")
            .unwrap();
        let id = hub
            .launch_test_agent(&room.code, Provider::Claude, &["Code"])
            .unwrap();
        hub.conn()
            .execute(
                "UPDATE members SET cli_session_id = NULL WHERE id = ?1",
                [id],
            )
            .unwrap();
        let job = hub.agent_job(id).unwrap().unwrap();
        assert!(job.session.is_none());
        let output = br#"{"type":"result","modelUsage":{"claude-opus":{"contextWindow":1000000}}}"#;
        save_session_details(
            &hub,
            &job,
            Some("new-session".into()),
            output,
            &CancellationToken::new(),
        )
        .unwrap();

        assert_eq!(
            hub.member(&job.key).unwrap().session_context_window,
            Some(1_000_000)
        );
        assert_eq!(
            hub.agent_job(id).unwrap().unwrap().session.as_deref(),
            Some("new-session")
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn agy_timeout_accounts_for_growth_only_in_the_original_session() {
        use crate::agents::{AGY_TURN_TOKENS, SessionSize};
        use crate::text::estimate_tokens;
        use std::time::Duration;

        let hub = Hub::new(crate::db::open_in_memory().unwrap());
        let folder = tempfile::tempdir().unwrap();
        let room = hub
            .create_room("", "Work", folder.path().to_str(), "review")
            .unwrap();
        let id = hub
            .launch_test_agent(&room.code, Provider::Antigravity, &["Code"])
            .unwrap();
        let eng = AgentEngine {
            claude: None,
            antigravity: None,
            codex: None,
            claude_mcp: folder.path().join("mcp.json"),
            timeout: Duration::from_millis(500),
        };
        let initial = 3_000;
        for (served, replace) in [(0, false), (60_000, false), (60_000, true)] {
            hub.set_agent_session(id, "original").unwrap();
            hub.note_session_size(id, SessionSize::Exact(initial))
                .unwrap();
            let job = hub.agent_job(id).unwrap().unwrap();
            let mut cmd = tokio::process::Command::new("/bin/sleep");
            cmd.arg("30").kill_on_drop(true);
            let mut started = false;
            let mut report = TurnReport::default();
            let (result, ()) = tokio::join!(
                biased;
                run_spawned(&hub, &eng, &job, cmd, CancellationToken::new(), &mut started, &mut report),
                async {
                    assert_eq!(hub.turn_measure(id), Some((0, 0)));
                    hub.note_served(&job.key, &"字".repeat(served));
                    if replace {
                        hub.set_agent_session(id, "replacement").unwrap();
                    }
                },
            );
            assert!(started);
            assert!(result.unwrap_err().to_string().contains("timeout"));
            let stored: i64 = hub
                .conn()
                .query_row(
                    "SELECT session_tokens FROM members WHERE id = ?1",
                    [id],
                    |row| row.get(0),
                )
                .unwrap();
            let growth = (served + estimate_tokens(&prompt(&job))) as i64;
            let expected = if replace {
                initial
            } else {
                initial + growth.max(AGY_TURN_TOKENS)
            };
            assert_eq!(stored, expected);
        }
    }

    #[cfg(unix)]
    fn first_turn(provider: Provider) -> (Hub, AgentJob, AgentEngine, tempfile::TempDir) {
        let hub = Hub::new(crate::db::open_in_memory().unwrap());
        let folder = tempfile::tempdir().unwrap();
        let room = hub
            .create_room("", "Work", folder.path().to_str(), "review")
            .unwrap();
        let id = hub
            .launch_test_agent(&room.code, provider, &["Code"])
            .unwrap();
        let job = hub.agent_job(id).unwrap().unwrap();
        assert!(job.session.is_none());
        let eng = AgentEngine {
            claude: None,
            antigravity: None,
            codex: None,
            claude_mcp: folder.path().join("mcp.json"),
            timeout: std::time::Duration::from_secs(60),
        };
        (hub, job, eng, folder)
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_cancelled_first_turn_keeps_its_session() {
        for (provider, first_line) in [
            (
                Provider::Antigravity,
                r#"{"event":"init","conversation_id":"first"}"#,
            ),
            (
                Provider::Codex,
                r#"{"type":"thread.started","thread_id":"first"}"#,
            ),
        ] {
            let (hub, job, eng, folder) = first_turn(provider);
            let mut cmd = crate::agents::command(std::path::Path::new("/bin/sh"));
            cmd.current_dir(folder.path())
                .args(["-c", "echo \"$1\"; echo $$ > pid; exec sleep 30", "sh"])
                .arg(first_line);
            let cancel = CancellationToken::new();
            let mut started = false;
            let mut report = TurnReport::default();
            let turn = run_spawned(
                &hub,
                &eng,
                &job,
                cmd,
                cancel.clone(),
                &mut started,
                &mut report,
            );
            let stop_after_init = async {
                while hub.saved_session(job.member_id).unwrap().is_none() {
                    tokio::time::sleep(std::time::Duration::from_millis(10)).await;
                }
                while !folder.path().join("pid").exists() {
                    tokio::time::sleep(std::time::Duration::from_millis(10)).await;
                }
                cancel.cancel();
            };
            let (result, ()) = tokio::time::timeout(std::time::Duration::from_secs(20), async {
                tokio::join!(turn, stop_after_init)
            })
            .await
            .unwrap();

            assert!(result.unwrap_err().to_string().contains("Cancelled"));
            assert_eq!(
                hub.saved_session(job.member_id).unwrap().as_deref(),
                Some("first")
            );
            // The stopped work counts towards the switch to a new session.
            if provider == Provider::Antigravity {
                let tokens: i64 = hub
                    .conn()
                    .query_row(
                        "SELECT session_tokens FROM members WHERE id = ?1",
                        [job.member_id],
                        |row| row.get(0),
                    )
                    .unwrap();
                assert!(tokens >= crate::agents::AGY_TURN_TOKENS);
            }
            // The turn reports its end only after its process has exited and was reaped.
            let pid: i32 = std::fs::read_to_string(folder.path().join("pid"))
                .unwrap()
                .trim()
                .parse()
                .unwrap();
            // SAFETY: Signal 0 only checks whether the process exists.
            assert_ne!(unsafe { libc::kill(pid, 0) }, 0, "{provider:?}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_late_session_id_does_not_undo_a_restart() {
        for provider in [Provider::Antigravity, Provider::Codex] {
            let (hub, job, _eng, _folder) = first_turn(provider);
            let cancel = CancellationToken::new();
            crate::lock_or_recover(&hub.agent_runs, "agent_runs")
                .insert(job.member_id, cancel.clone());

            hub.restart_agent(job.member_id).unwrap();
            hub.save_turn_session(job.member_id, "stopped", &cancel)
                .unwrap();
            save_session_details(&hub, &job, Some("stopped".into()), b"", &cancel).unwrap();
            hub.note_stopped_session_size(&job, Some("stopped"));

            let (session, tokens): (Option<String>, i64) = hub
                .conn()
                .query_row(
                    "SELECT cli_session_id, session_tokens FROM members WHERE id = ?1",
                    [job.member_id],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .unwrap();
            assert_eq!((session, tokens), (None, 0), "{provider:?}");
        }
    }
}
