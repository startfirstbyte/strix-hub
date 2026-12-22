//! Running a script of a skill revision during a turn (#46).
//!
//! An agent never runs a skill script through its own shell. It asks with `hub_skill_run`, and the
//! Hub takes the script from the revision the agent loaded in this turn, checks its SHA-256, shows
//! the whole script on an approval card, and runs it itself in the project directory as the desktop
//! user. A run needs approval unless the user always allows that script in the project (see the
//! `trust` module) and the turn has a permission mode, which a room with legacy settings does not.
//! No permission rule is saved. The
//! provider's sandbox does not apply, because the provider does not run the script.

use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail, ensure};
use rusqlite::Connection;

use super::agent::SCRIPT_HASH_CHARS;
use super::documents::size_label;
use super::scripts::{self, Interpreter, SkillScript};
use super::{LOG_TARGET, trust};
use crate::agents::TurnAccess;
use crate::files::sha256_bytes;
use crate::hub::{Hub, Member, insert_event};
use crate::permissions::{DenialSource, WritePolicy, is_dangerous, one_line, was_approved_always};

/// Tool name of the approval card and of blocked-action logs.
pub(crate) const SKILL_SCRIPT_TOOL: &str = "SkillScript";
/// Longest time a script may run.
pub(crate) const SCRIPT_TIMEOUT: Duration = Duration::from_secs(120);
const CARD_REASON: &str = "Run a skill script";
const ALREADY_RUNNING: &str =
    "This script is already running. Wait for its result instead of running it again.";

/// Everything a run needs, read again after approval so a change in between stops the run.
#[derive(Debug, Clone, PartialEq, Eq)]
struct ScriptRun {
    skill_id: i64,
    skill_name: String,
    revision: i64,
    script: SkillScript,
    folder: PathBuf,
    program: PathBuf,
}

impl ScriptRun {
    /// The approval card. It names the skill, revision, script and hash, and shows the whole
    /// script, which is what runs.
    fn card(&self) -> String {
        let meta = &self.script.meta;
        format!(
            "Skill #{} {}, revision {}\nScript {} ({}), {}, SHA-256 {}\nStrix runs the stored script with {} in {}. The provider sandbox does not apply.\n\n{}",
            self.skill_id,
            self.skill_name,
            self.revision,
            meta.name,
            meta.interpreter.as_str(),
            size_label(self.script.content.len()),
            meta.sha256,
            self.program.display(),
            self.folder.display(),
            self.script.content
        )
    }

    /// The room event of a finished run. A run without a card says so and names the hash.
    fn event(&self, member: &str, trusted: bool, result: &str) -> String {
        let meta = &self.script.meta;
        let ran = format!(
            "{member} ran script {} from skill #{} {} (revision {})",
            meta.name, self.skill_id, self.skill_name, self.revision
        );
        if !trusted {
            return format!("{ran}: {result}");
        }
        let hash: String = meta.sha256.chars().take(SCRIPT_HASH_CHARS).collect();
        format!("{ran} without asking, because you always allow it (SHA-256 {hash}): {result}")
    }
}

/// A script that is running. While it lives, the same agent cannot start the same script again.
///
/// Stopping the turn drops the run midway. The room then still learns that the script started,
/// because a run without a card leaves no other trace there.
struct RunningScript<'a> {
    hub: &'a Hub,
    key: (i64, i64),
    room_id: i64,
    /// The room event to post when the run is dropped before it finished.
    stopped_event: Option<String>,
}

impl Drop for RunningScript<'_> {
    fn drop(&mut self) {
        crate::lock_or_recover(&self.hub.running_scripts, "running_scripts").remove(&self.key);
        let Some(event) = self.stopped_event.take() else {
            return;
        };
        if let Err(error) = insert_event(&self.hub.conn(), self.room_id, &event) {
            tracing::warn!(target: LOG_TARGET, member = self.key.0, script = self.key.1, "Could not post the stopped script run: {error}");
        }
    }
}

impl Hub {
    /// MCP tool `hub_skill_run`: run a script of a skill the agent loaded in this turn, after the
    /// user approves the run or without a card when
    /// the project always allows the script.
    ///
    /// Fails without running anything when the turn cannot write, the skill was not loaded in this
    /// turn, the script is unknown, its stored text does not match its hash, its interpreter is not
    /// on PATH, or the user declines. Stopping the turn stops the script.
    #[cfg(test)]
    pub(crate) async fn run_skill_script(
        &self,
        key: &str,
        skill_id: i64,
        name: &str,
    ) -> Result<String> {
        let member = self.member(key)?;
        let (cancelled, exited) = self.turn_tokens(member.id).ok_or_else(|| {
            self.log_provider_block(member.id, SKILL_SCRIPT_TOOL, DenialSource::TurnEnded);
            anyhow!("Turn ended")
        })?;
        tokio::select! {
            biased;
            () = cancelled.cancelled() => Err(anyhow!("Turn cancelled. Check the outcome before any further action.")),
            () = exited.cancelled() => Err(anyhow!("Turn ended. Check the outcome before any further action.")),
            result = self.review_and_run_script(&member, skill_id, name) => result,
        }
    }

    /// Blocking-pool variant of `run_skill_script` for the MCP `hub_skill_run` tool.
    pub(crate) async fn run_skill_script_blocking(
        self: &std::sync::Arc<Self>,
        key: String,
        skill_id: i64,
        name: String,
    ) -> Result<String> {
        let (member, cancelled, exited) = self
            .run_blocking(move |h| {
                let member = h.member(&key)?;
                let (cancelled, exited) = h.turn_tokens(member.id).ok_or_else(|| {
                    h.log_provider_block(member.id, SKILL_SCRIPT_TOOL, DenialSource::TurnEnded);
                    anyhow!("Turn ended")
                })?;
                Ok((member, cancelled, exited))
            })
            .await?;
        tokio::select! {
            biased;
            () = cancelled.cancelled() => Err(anyhow!("Turn cancelled. Check the outcome before any further action.")),
            () = exited.cancelled() => Err(anyhow!("Turn ended. Check the outcome before any further action.")),
            result = self.review_and_run_script_blocking(member, skill_id, name) => result,
        }
    }

    async fn review_and_run_script_blocking(
        self: &std::sync::Arc<Self>,
        member: Member,
        skill_id: i64,
        name: String,
    ) -> Result<String> {
        let member_prep = member.clone();
        let name_prep = name.clone();
        let (run, trusted) = self
            .run_blocking(move |h| {
                let run = h.prepare_script_run(&member_prep, skill_id, &name_prep)?;
                let trusted = h.runs_without_asking(&member_prep, &run)?;
                Ok((run, trusted))
            })
            .await?;
        if !trusted {
            self.ask_to_run_blocking(&member, &name, &run).await?;
        }
        let mut running = self.start_script(&member, &run, trusted)?;
        let meta = &run.script.meta;
        tracing::info!(target: LOG_TARGET, member = member.id, skill = skill_id, revision = run.revision, script = meta.id, trusted, "Running skill script");
        let outcome = execute_within(&run, SCRIPT_TIMEOUT).await;
        running.stopped_event = None;
        let result = match &outcome {
            Ok(output) => output.lines().next().unwrap_or_default().to_owned(),
            Err(error) => error.to_string(),
        };
        let event = run.event(&member.label, trusted, &one_line(&result, 200));
        let room_id = member.room_id;
        self.run_blocking(move |h| {
            insert_event(&h.conn(), room_id, &event)?;
            Ok(())
        })
        .await?;
        outcome.map(|output| {
            format!(
                "Script {} from skill #{skill_id} revision {} finished. Exit status and output:\n{output}",
                meta.name, run.revision
            )
        })
    }

    async fn ask_to_run_blocking(
        self: &std::sync::Arc<Self>,
        member: &Member,
        name: &str,
        run: &ScriptRun,
    ) -> Result<()> {
        let member_id = member.id;
        let card = run.card();
        let script_id = run.script.meta.id;
        self.run_blocking(move |h| {
            ensure!(
                !crate::lock_or_recover(&h.running_scripts, "running_scripts")
                    .contains(&(member_id, script_id)),
                ALREADY_RUNNING
            );
            let waiting: bool = h.conn().query_row(
                "SELECT EXISTS(SELECT 1 FROM permission_requests
                 WHERE member_id = ?1 AND tool_name = ?2 AND command = ?3 AND status = 'pending')",
                rusqlite::params![member_id, SKILL_SCRIPT_TOOL, card],
                |row| row.get(0),
            )?;
            ensure!(
                !waiting,
                "A run of this script is already waiting for approval. Wait for the user's answer instead of asking again."
            );
            Ok(())
        })
        .await?;
        let request = self
            .provider_approval_id_blocking(
                member.id,
                SKILL_SCRIPT_TOOL,
                run.card(),
                Some(CARD_REASON.to_owned()),
            )
            .await?
            .context("Script run declined or approval expired. Stop without retrying.")?;
        let member_check = member.clone();
        let name_check = name.to_owned();
        let expected_run = run.clone();
        self.run_blocking(move |h| {
            // Access, the project or the loaded revision can change while the card waits.
            ensure!(
                h.prepare_script_run(&member_check, expected_run.skill_id, &name_check)?
                    == expected_run,
                "Turn, project or script changed after approval. The script did not run."
            );
            let conn = h.conn();
            if was_approved_always(&conn, request)?
                && trust::add(
                    &conn,
                    member_check.room_id,
                    expected_run.skill_id,
                    &expected_run.script.meta,
                )?
            {
                tracing::info!(target: LOG_TARGET, member = member_check.id, room = member_check.room_id, skill = expected_run.skill_id, request_id = request, "Skill script always allowed");
            }
            Ok(())
        })
        .await
    }

    #[cfg(test)]
    async fn review_and_run_script(
        &self,
        member: &Member,
        skill_id: i64,
        name: &str,
    ) -> Result<String> {
        let run = self.prepare_script_run(member, skill_id, name)?;
        let trusted = self.runs_without_asking(member, &run)?;
        if !trusted {
            self.ask_to_run(member, name, &run).await?;
        }
        let mut running = self.start_script(member, &run, trusted)?;
        let meta = &run.script.meta;
        tracing::info!(target: LOG_TARGET, member = member.id, skill = skill_id, revision = run.revision, script = meta.id, trusted, "Running skill script");
        let outcome = execute_within(&run, SCRIPT_TIMEOUT).await;
        running.stopped_event = None;
        let result = match &outcome {
            Ok(output) => output.lines().next().unwrap_or_default().to_owned(),
            Err(error) => error.to_string(),
        };
        insert_event(
            &self.conn(),
            member.room_id,
            &run.event(&member.label, trusted, &one_line(&result, 200)),
        )?;
        outcome.map(|output| {
            format!(
                "Script {} from skill #{skill_id} revision {} finished. Exit status and output:\n{output}",
                meta.name, run.revision
            )
        })
    }

    /// Register a run that is about to start. Fails when this agent already runs the same script: a
    /// provider that retries a slow call would otherwise run it twice, with no card to stop it.
    fn start_script(
        &self,
        member: &Member,
        run: &ScriptRun,
        trusted: bool,
    ) -> Result<RunningScript<'_>> {
        let key = (member.id, run.script.meta.id);
        ensure!(
            crate::lock_or_recover(&self.running_scripts, "running_scripts").insert(key),
            ALREADY_RUNNING
        );
        Ok(RunningScript {
            hub: self,
            key,
            room_id: member.room_id,
            stopped_event: Some(run.event(
                &member.label,
                trusted,
                "stopped before it finished. Check what it changed.",
            )),
        })
    }

    /// Whether this run needs no card: the turn's mode honors trusts, the project always allows
    /// this exact script, and nothing the card path checks would stop it.
    fn runs_without_asking(&self, member: &Member, run: &ScriptRun) -> Result<bool> {
        if self.active_permission_mode(member.id).is_none() {
            return Ok(false);
        }
        let conn = self.conn();
        Ok(
            trust::is_trusted(&conn, member.room_id, run.skill_id, &run.script.meta)?
                && self.write_policy(&conn, member.id)? == WritePolicy::Full
                // The danger patterns are a setting that can change after the user allowed it.
                && !is_dangerous(SKILL_SCRIPT_TOOL, &run.card()),
        )
    }

    /// Ask the user to approve `run`, check that nothing changed while the card waited, and
    /// remember an "Always allow" answer.
    #[cfg(test)]
    async fn ask_to_run(&self, member: &Member, name: &str, run: &ScriptRun) -> Result<()> {
        self.ensure_not_running(member.id, run)?;
        self.ensure_no_pending_card(member.id, run)?;
        let request = self
            .provider_approval_id(member.id, SKILL_SCRIPT_TOOL, &run.card(), Some(CARD_REASON))
            .await?
            .context("Script run declined or approval expired. Stop without retrying.")?;
        // Access, the project or the loaded revision can change while the card waits.
        ensure!(
            self.prepare_script_run(member, run.skill_id, name)? == *run,
            "Turn, project or script changed after approval. The script did not run."
        );
        let conn = self.conn();
        if was_approved_always(&conn, request)?
            && trust::add(&conn, member.room_id, run.skill_id, &run.script.meta)?
        {
            tracing::info!(target: LOG_TARGET, member = member.id, room = member.room_id, skill = run.skill_id, request_id = request, "Skill script always allowed");
        }
        Ok(())
    }

    /// Refuse a card for a script this agent is still running, because `start_script` would refuse
    /// the run after the user approved it.
    #[cfg(test)]
    fn ensure_not_running(&self, member_id: i64, run: &ScriptRun) -> Result<()> {
        let running = crate::lock_or_recover(&self.running_scripts, "running_scripts")
            .contains(&(member_id, run.script.meta.id));
        ensure!(!running, ALREADY_RUNNING);
        Ok(())
    }

    /// Refuse a second card for a run that is already waiting for the user. A provider that retries
    /// a slow call would otherwise stack identical cards.
    #[cfg(test)]
    fn ensure_no_pending_card(&self, member_id: i64, run: &ScriptRun) -> Result<()> {
        let waiting: bool = self.conn().query_row(
            "SELECT EXISTS(SELECT 1 FROM permission_requests
             WHERE member_id = ?1 AND tool_name = ?2 AND command = ?3 AND status = 'pending')",
            rusqlite::params![member_id, SKILL_SCRIPT_TOOL, run.card()],
            |row| row.get(0),
        )?;
        ensure!(
            !waiting,
            "A run of this script is already waiting for approval. Wait for the user's answer instead of asking again."
        );
        Ok(())
    }

    /// Check that this turn may run the script, and read it from the loaded revision.
    fn prepare_script_run(&self, member: &Member, skill_id: i64, name: &str) -> Result<ScriptRun> {
        let job = self.agent_job(member.id)?.context("Agent unavailable")?;
        if !job.can_write || self.active_turn_access(member.id) == Some(TurnAccess::Read) {
            self.log_blocked_action(
                DenialSource::WritePolicy,
                SKILL_SCRIPT_TOOL,
                member.id,
                member.room_id,
            );
            bail!("Running a skill script needs a turn with write access.");
        }
        let Some(revision_id) = self.loaded_skill_revision(member.id, skill_id) else {
            bail!("Load skill #{skill_id} with hub_skill in this turn before you run its scripts.");
        };
        let (skill_name, revision, script) = {
            let conn = self.conn();
            let (skill_name, revision) = revision_label(&conn, revision_id)?;
            let script = scripts::find_by_name(&conn, revision_id, name)?;
            (skill_name, revision, script)
        };
        let Some(script) = script else {
            bail!(
                "Skill #{skill_id} has no script named {}. Choose one from the hub_skill result.",
                one_line(name, 120)
            );
        };
        if sha256_bytes(script.content.as_bytes()) != script.meta.sha256 {
            self.log_provider_block(member.id, SKILL_SCRIPT_TOOL, DenialSource::NotReviewable);
            bail!(
                "Script {} does not match its SHA-256 hash, so it did not run. Tell the user.",
                script.meta.name
            );
        }
        let program = interpreter_program(script.meta.interpreter)?;
        ensure_outside_data_dir(&job.folder)?;
        Ok(ScriptRun {
            skill_id,
            skill_name,
            revision,
            script,
            folder: job.folder,
            program,
        })
    }
}

/// The skill name and revision number of a revision.
fn revision_label(conn: &Connection, revision_id: i64) -> Result<(String, i64)> {
    Ok(conn.query_row(
        "SELECT name, revision FROM skill_revisions WHERE id = ?1",
        [revision_id],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?)
}

/// The folder that holds one private subfolder per script run.
///
/// It is not under the system temp folder. Provider sandboxes such as Codex workspace-write may
/// write there, which would let an agent plant files next to the script or swap the script after
/// the hash check. The Strix data directory is outside every provider's writable roots. Tests use
/// a temp folder so they never touch the user's real data directory.
fn runs_root() -> PathBuf {
    #[cfg(not(test))]
    return crate::data_dir().join("skill-runs");
    #[cfg(test)]
    return std::env::temp_dir().join("strix-test-skill-runs");
}

/// Refuse a project folder inside the Strix data directory, where an agent could reach the
/// database and the private run folders.
fn ensure_outside_data_dir(project: &Path) -> Result<()> {
    if cfg!(test) {
        return Ok(());
    }
    let data = crate::data_dir();
    let inside = |folder: &Path| {
        let canonical = |path: &Path| path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
        canonical(folder).starts_with(canonical(&data))
    };
    ensure!(
        !inside(project),
        "The project folder is inside the Strix data directory, so the script did not run."
    );
    Ok(())
}

/// Run the script and give up after `limit`. The run is dropped when the limit passes, which stops
/// the script and any background process it started.
async fn execute_within(run: &ScriptRun, limit: Duration) -> Result<String> {
    tokio::time::timeout(limit, execute(run))
        .await
        .unwrap_or_else(|_| {
            Err(anyhow!(
                "Script timed out. Check the outcome before any retry."
            ))
        })
}

/// Write the approved script to a new private folder, check the bytes on disk, and run them in the
/// project directory. The folder is removed when the run ends.
async fn execute(run: &ScriptRun) -> Result<String> {
    let meta = &run.script.meta;
    let root = runs_root();
    std::fs::create_dir_all(&root).context("Could not create the script run folder")?;
    let folder = tempfile::Builder::new()
        .prefix("run-")
        .tempdir_in(&root)
        .context("Could not create a folder for the script")?;
    // Names are checked as one portable file name when the user saves the skill.
    let path = folder.path().join(&meta.name);
    std::fs::write(&path, run.script.content.as_bytes()).context("Could not write the script")?;
    let written = std::fs::read(&path).context("Could not read the script back")?;
    ensure!(
        sha256_bytes(&written) == meta.sha256,
        "The script on disk does not match its SHA-256 hash, so it did not run."
    );
    let mut command = crate::agents::command(&run.program);
    command
        .args(interpreter_args(meta.interpreter))
        .arg(&path)
        .current_dir(&run.folder)
        .env_remove("GEMINI_API_KEY")
        .env_remove("ENV")
        .env_remove("BASH_ENV")
        .stdin(std::process::Stdio::null());
    crate::agents::proctree::capture_reviewed(&mut command).await
}

fn interpreter_args(interpreter: Interpreter) -> &'static [&'static str] {
    match interpreter {
        Interpreter::Pwsh => &["-NoProfile", "-NonInteractive", "-File"],
        // Isolated mode: the script folder is not put on sys.path, and PYTHON* variables and the
        // user site are ignored, so nothing next to the script or in the user's setup can load.
        Interpreter::Python => &["-I"],
        Interpreter::Sh | Interpreter::Node => &[],
    }
}

/// The program that runs scripts for `interpreter`, from PATH.
fn interpreter_program(interpreter: Interpreter) -> Result<PathBuf> {
    let python: &[&str] = if cfg!(windows) {
        &["python", "py"]
    } else {
        &["python3", "python"]
    };
    let found = match interpreter {
        Interpreter::Sh => sh_program(),
        Interpreter::Pwsh => find_program(&["pwsh"]),
        Interpreter::Python => find_program(python),
        Interpreter::Node => find_program(&["node"]),
    };
    found.with_context(|| {
        format!(
            "{} is not on PATH, so the script did not run. Tell the user.",
            interpreter.as_str()
        )
    })
}

#[cfg(not(windows))]
fn sh_program() -> Option<PathBuf> {
    Some(PathBuf::from("/bin/sh"))
}

/// Git for Windows ships `sh.exe`. PATH often holds only its `cmd` folder.
#[cfg(windows)]
fn sh_program() -> Option<PathBuf> {
    find_program(&["sh"]).or_else(|| {
        let git = find_program(&["git"])?;
        let sh = git.parent()?.parent()?.join("bin").join("sh.exe");
        sh.is_file().then_some(sh)
    })
}

/// The first of `names` found in an absolute PATH folder. A relative folder such as `.` could pick
/// up a program from the project, and the Windows Store aliases only open the Store.
fn find_program(names: &[&str]) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    names.iter().find_map(|name| {
        let file = if cfg!(windows) {
            format!("{name}.exe")
        } else {
            (*name).to_owned()
        };
        std::env::split_paths(&path)
            .filter(|dir| dir.is_absolute() && !is_store_alias_folder(dir))
            .map(|dir| dir.join(&file))
            .find(|candidate| candidate.is_file())
    })
}

fn is_store_alias_folder(dir: &Path) -> bool {
    cfg!(windows)
        && dir
            .components()
            .any(|part| part.as_os_str().eq_ignore_ascii_case("WindowsApps"))
}

#[cfg(test)]
mod tests;
