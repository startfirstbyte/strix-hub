//! Running a script of a skill revision during a turn (#46).
//!
//! An agent never runs a skill script through its own shell. It asks with `hub_skill_run`, and the
//! Hub takes the script from the revision the agent loaded in this turn, checks its SHA-256, shows
//! the whole script on an approval card, and runs it itself in the project directory as the desktop
//! user. Every run needs its own approval, in every room permission mode, and no rule is saved.
//! The provider's sandbox does not apply, because the provider does not run the script.

use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail, ensure};
use rusqlite::Connection;

use super::LOG_TARGET;
use super::documents::size_label;
use super::scripts::{self, Interpreter, SkillScript};
use crate::agents::TurnAccess;
use crate::files::sha256_bytes;
use crate::hub::{Hub, Member, insert_event};
use crate::permissions::{DenialSource, one_line};

/// Tool name of the approval card and of blocked-action logs.
pub(crate) const SKILL_SCRIPT_TOOL: &str = "SkillScript";
/// Longest time a script may run.
const SCRIPT_TIMEOUT: Duration = Duration::from_secs(120);
const CARD_REASON: &str = "Run a skill script";

/// Everything a run needs, read again after approval so a change in between stops the run.
#[derive(Debug, PartialEq, Eq)]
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
}

impl Hub {
    /// MCP tool `hub_skill_run` and the isolated Antigravity action `skill_run`: run a script of a
    /// skill the agent loaded in this turn, after the user approves this run.
    ///
    /// Fails without running anything when the turn cannot write, the skill was not loaded in this
    /// turn, the script is unknown, its stored text does not match its hash, its interpreter is not
    /// on PATH, or the user declines. Stopping the turn stops the script.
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

    async fn review_and_run_script(
        &self,
        member: &Member,
        skill_id: i64,
        name: &str,
    ) -> Result<String> {
        let run = self.prepare_script_run(member, skill_id, name)?;
        let approved = self
            .provider_approval_id(member.id, SKILL_SCRIPT_TOOL, &run.card(), Some(CARD_REASON))
            .await?;
        ensure!(
            approved.is_some(),
            "Script run declined or approval expired. Stop without retrying."
        );
        // Access, the project or the loaded revision can change while the card waits.
        ensure!(
            self.prepare_script_run(member, skill_id, name)? == run,
            "Turn, project or script changed after approval. The script did not run."
        );
        let meta = &run.script.meta;
        tracing::info!(target: LOG_TARGET, member = member.id, skill = skill_id, revision = run.revision, script = meta.id, "Running skill script");
        let outcome = tokio::time::timeout(SCRIPT_TIMEOUT, execute(&run))
            .await
            .unwrap_or_else(|_| {
                Err(anyhow!(
                    "Script timed out. Check the outcome before any retry."
                ))
            });
        let result = match &outcome {
            Ok(output) => output.lines().next().unwrap_or_default().to_owned(),
            Err(error) => error.to_string(),
        };
        insert_event(
            &self.conn(),
            member.room_id,
            &format!(
                "{} ran script {} from skill #{} {} (revision {}): {}",
                member.label,
                meta.name,
                skill_id,
                run.skill_name,
                run.revision,
                one_line(&result, 200)
            ),
        )?;
        outcome.map(|output| {
            format!(
                "Script {} from skill #{skill_id} revision {} finished. Exit status and output:\n{output}",
                meta.name, run.revision
            )
        })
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

/// Write the approved script to a new private folder, check the bytes on disk, and run them in the
/// project directory. The folder is removed when the run ends.
async fn execute(run: &ScriptRun) -> Result<String> {
    let meta = &run.script.meta;
    let folder = tempfile::Builder::new()
        .prefix("strix-skill-script-")
        .tempdir()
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
        Interpreter::Sh | Interpreter::Python | Interpreter::Node => &[],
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
