//! Only the Hub applies changes requested by the isolated ACP worker.
use crate::harness::profiles::software::{SoftwareTask, verification::Evidence};
use crate::permissions::DenialSource;
use crate::{agents::AgentJob, hub::Hub, permissions::RoomPermissionMode};
use anyhow::{Context, Result, ensure};
use std::{
    fs,
    io::Write,
    path::{Component, Path, PathBuf},
};
use tokio_util::sync::CancellationToken;

mod project;
use project::*;

fn recheck_write_access(hub: &Hub, job: &AgentJob, tool: &'static str) -> Result<()> {
    let source = if hub.active_permission_mode(job.member_id) != job.permission_mode {
        DenialSource::TurnEnded
    } else if hub
        .agent_job(job.member_id)?
        .is_some_and(|current| current.can_write && current.folder == job.folder)
    {
        return Ok(());
    } else {
        DenialSource::WritePolicy
    };
    hub.log_blocked_action(source, tool, job.member_id, job.room_id);
    anyhow::bail!("Write access changed")
}

async fn run_command(hub: &Hub, job: &AgentJob, script: &str) -> Result<String> {
    ensure!(job.can_write && !script.chars().any(char::is_control), {
        let source = if job.can_write {
            DenialSource::NotReviewable
        } else {
            DenialSource::WritePolicy
        };
        hub.log_blocked_action(source, "Bash", job.member_id, job.room_id);
        "Command unavailable"
    });
    ensure!(
        hub.ask_provider_approval(
            job.member_id,
            "Bash",
            script,
            Some("PowerShell in the project directory")
        )
        .await?,
        Declined("Command declined")
    );
    recheck_write_access(hub, job, "Bash")?;
    let powershell =
        powershell_path().context("Antigravity isolation requires PowerShell 7 on PATH")?;
    execute_powershell(&powershell, &job.folder, script).await
}

pub(crate) async fn execute_powershell(
    powershell: &Path,
    folder: &Path,
    script: &str,
) -> Result<String> {
    use base64::{Engine, engine::general_purpose::STANDARD};

    // PowerShell decodes the reviewed text without a second command-line quoting pass.
    let encoded = STANDARD.encode(
        script
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect::<Vec<_>>(),
    );
    let mut command = crate::agents::command(powershell);
    command
        .args(["-NoProfile", "-NonInteractive", "-EncodedCommand", &encoded])
        .current_dir(folder)
        .env_remove("GEMINI_API_KEY")
        .stdin(std::process::Stdio::null());
    crate::agents::proctree::capture_reviewed(&mut command).await
}

pub(crate) fn powershell_path() -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|dir| dir.join("pwsh.exe"))
        .find(|candidate| candidate.is_file())
        .and_then(|candidate| candidate.canonicalize().ok())
}

#[cfg(windows)]
pub(in crate::agents) struct ReviewEnvironment {
    executable: PathBuf,
    powershell: PathBuf,
    home: PathBuf,
}

#[cfg(windows)]
impl ReviewEnvironment {
    pub(in crate::agents) fn resolve(executable: Option<&Path>) -> Result<Self, &'static str> {
        Self::with_paths(executable, powershell_path(), worker_home().ok())
    }

    fn with_paths(
        executable: Option<&Path>,
        powershell: Option<PathBuf>,
        home: Option<PathBuf>,
    ) -> Result<Self, &'static str> {
        let executable = executable
            .and_then(|path| path.canonicalize().ok())
            .filter(|path| {
                path.is_file()
                    && path
                        .extension()
                        .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
            })
            .ok_or(
                "Antigravity isolation requires a native agy.exe. Select it in provider settings.",
            )?;
        let powershell =
            powershell.ok_or("Antigravity isolation requires PowerShell 7 on PATH.")?;
        let home = home
            .filter(|home| profile_ready(home))
            .ok_or("Antigravity needs its Windows isolation profile. Run antigravity-worker.ps1 -Login with PowerShell 7 from the Strix installation's scripts folder.")?;
        Ok(Self {
            executable,
            powershell,
            home,
        })
    }
}

#[cfg(windows)]
pub(super) fn review_command(
    engine: &crate::agents::AgentEngine,
) -> Result<tokio::process::Command> {
    let environment =
        ReviewEnvironment::resolve(engine.antigravity.as_deref()).map_err(anyhow::Error::msg)?;
    let mut cmd = crate::agents::command(&environment.powershell);
    cmd.args([
        "-NoProfile",
        "-NonInteractive",
        "-Command",
        r#"
        $ErrorActionPreference = 'Stop'
        Add-Type -TypeDefinition $env:STRIX_WORKER_SOURCE
        $worker = [AntigravityWorker]::new()
        if ($env:STRIX_TEST_KEY -eq '1') {
            $worker.GeminiApiKey = [Environment]::GetEnvironmentVariable('GEMINI_API_KEY','User')
        }
        try { $worker.Serve($env:STRIX_WORKER_EXE, $env:STRIX_WORKER_HOME) }
        finally { $worker.Dispose() }
    "#,
    ])
    .env(
        "STRIX_WORKER_SOURCE",
        include_str!("../../../../../scripts/AntigravityWorker.cs"),
    )
    .env("STRIX_WORKER_EXE", environment.executable)
    .env("STRIX_WORKER_HOME", environment.home);
    cmd.env_remove("STRIX_TEST_KEY");
    #[cfg(test)]
    if std::env::var("STRIX_TEST_AGY_API").as_deref() == Ok("1") {
        cmd.env("STRIX_TEST_KEY", "1");
    }
    Ok(cmd)
}

#[cfg(windows)]
fn profile_ready(home: &Path) -> bool {
    #[cfg(test)]
    if std::env::var("STRIX_TEST_AGY_API").as_deref() == Ok("1") {
        return home.is_dir();
    }
    home.join(".gemini/antigravity-cli/antigravity-oauth-token")
        .is_file()
}

fn worker_home() -> Result<PathBuf> {
    let home = dirs::data_local_dir()
        .context("Missing local application directory")?
        .join("Packages/Strix.Antigravity.Review/LocalState");
    #[cfg(test)]
    if std::env::var("STRIX_TEST_AGY_API").as_deref() == Ok("1") {
        return Ok(home.join("api-test"));
    }
    Ok(home)
}

use super::review_rpc::Rpc;
use serde_json::json;

#[derive(serde::Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
enum Request {
    List {
        path: Option<String>,
        prefix: Option<String>,
    },
    History {
        message_id: Option<i64>,
        after_id: Option<i64>,
        through_id: Option<i64>,
    },
    Skill {
        skill_id: i64,
    },
    SkillDocument {
        skill_id: i64,
        name: String,
        page: Option<usize>,
    },
    SkillPropose {
        name: String,
        description: String,
        instructions: String,
    },
    SkillRun {
        skill_id: i64,
        script: String,
    },
    DigestUpdate {
        decisions: String,
    },
    SessionHandoff {
        text: String,
    },
    Read {
        path: String,
    },
    Write {
        path: String,
        content: String,
    },
    Delete {
        path: String,
    },
    Command {
        script: String,
    },
    CreateTasks {
        tasks: Vec<SoftwareTask>,
    },
    UpdateTask {
        task_id: i64,
        state: String,
        waiting_on: Option<String>,
        note: Option<String>,
        #[serde(default)]
        evidence: Vec<Evidence>,
    },
    ReviewTask {
        task_id: i64,
        round: i64,
        findings: Vec<String>,
    },
    Answer {
        text: String,
    },
}

const MAX_LIST_ENTRIES: usize = 128;

fn list_project_files(root: &Path, path: Option<&str>, prefix: Option<&str>) -> Result<String> {
    let path = path.filter(|path| !path.is_empty() && *path != ".");
    let directory = match path {
        Some(path) => project_file(root, path)?,
        None => root.canonicalize()?,
    };
    let mut entries = Vec::new();
    let mut truncated = false;
    for entry in fs::read_dir(directory)? {
        let entry = entry?;
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        if !name.starts_with(prefix.unwrap_or_default()) {
            continue;
        }
        let child = path.map_or_else(|| name.to_owned(), |path| format!("{path}/{name}"));
        if project_file(root, &child).is_err() {
            continue;
        }
        let kind = entry.file_type()?;
        if !kind.is_dir() && !kind.is_file() {
            continue;
        }
        if entries.len() == MAX_LIST_ENTRIES {
            truncated = true;
            break;
        }
        entries.push((name.to_owned(), kind.is_dir()));
    }
    entries.sort_unstable();
    let entries: Vec<_> = entries
        .into_iter()
        .map(|(name, directory)| json!({"name":name,"directory":directory}))
        .collect();
    Ok(json!({"entries":entries,"truncated":truncated}).to_string())
}

fn read_project_file(hub: &Hub, job: &AgentJob, path: &str) -> Result<String> {
    let requested = Path::new(path);
    let file = if requested.is_absolute() || requested.starts_with(crate::files::FILES_DIR) {
        let through = hub
            .isolated_read_boundary(job.member_id)
            .context("No active turn")?;
        let root = hub
            .project_folder(job.room_id)?
            .context("Missing project")?;
        let relative = requested.strip_prefix(&root).unwrap_or(requested);
        let name = relative
            .strip_prefix(crate::files::FILES_DIR)
            .context("Expected a shared attachment")?;
        ensure!(name.components().count() == 1, "Invalid attachment name");
        let stored = format!(
            "{}/{}",
            crate::files::FILES_DIR,
            name.to_str().context("Invalid name")?
        );
        let shared: bool = hub.conn().query_row(
            "SELECT EXISTS(SELECT 1 FROM attachments
             WHERE room_id = ?1 AND path = ?2 AND message_id <= ?3)",
            rusqlite::params![job.room_id, stored, through],
            |row| row.get(0),
        )?;
        ensure!(shared, "Attachment unavailable");
        resolve_project_path(&root.canonicalize()?, &stored, PathAccess::SharedAttachment)?
    } else {
        project_file(&job.folder, path)?
    };
    let bytes = snapshot(&file)?.context("File not found")?;
    let text = project_text(&bytes)?;
    Ok(json!({"file":text}).to_string())
}

enum ActionResult {
    NextPrompt(String),
    Answer(String),
}

fn task_response(result: Result<String>) -> String {
    match result {
        Ok(message) => json!({"result":message}),
        Err(error) => json!({"error":error.to_string()}),
    }
    .to_string()
}

fn propose_skill(
    hub: &Hub,
    key: &str,
    name: String,
    description: String,
    instructions: String,
) -> Result<String> {
    let draft = crate::skills::SkillDraft {
        name,
        description,
        instructions,
        documents: Vec::new(),
        scripts: Vec::new(),
    };
    hub.propose_skill(key, &draft)
}

fn digest_action_hint(member: &crate::hub::Member) -> &'static str {
    if member.check_digest_update_access().is_err() {
        return "";
    }
    if member.flow == "labels" {
        r#"When a decision is made or a task completes, update the room decisions with {"action":"digest_update","decisions":"Complete room decisions"} (hub_digest_update)."#
    } else {
        r#"For hub_digest_update use {"action":"digest_update","decisions":"Complete room decisions"}."#
    }
}

fn handoff_action_hint(job: &AgentJob) -> &'static str {
    if job.handoff_due {
        "\nYour session is close to its limit and will be replaced soon. Before you answer, save your current goal, progress, decisions and reasons, next steps, and files with {\"action\":\"session_handoff\",\"text\":\"Short session handoff\"}."
    } else {
        ""
    }
}

/// A page of room history, held to the messages the isolated turn may read.
fn isolated_history(
    hub: &Hub,
    job: &AgentJob,
    message_id: Option<i64>,
    after_id: Option<i64>,
    through_id: Option<i64>,
) -> Result<Result<String>> {
    let limit = hub
        .isolated_read_boundary(job.member_id)
        .context("No active turn")?;
    Ok(match message_id {
        Some(id) if id > limit => Err(anyhow::anyhow!("Message unavailable")),
        Some(_) => hub.history(&job.key, message_id, after_id, through_id),
        None => hub.history(
            &job.key,
            None,
            after_id,
            Some(through_id.unwrap_or(limit).min(limit)),
        ),
    })
}

/// Skill actions. Loading a skill, reading its documents and proposing one write nothing to the
/// project, so they are open to read-only turns. Running a script checks write access itself, and
/// the Hub asks the user before every run, in every permission mode.
async fn skill_action(hub: &Hub, job: &AgentJob, request: Request) -> String {
    match request {
        Request::Skill { skill_id } => task_response(hub.load_skill(&job.key, skill_id)),
        Request::SkillDocument {
            skill_id,
            name,
            page,
        } => task_response(hub.read_skill_document(&job.key, skill_id, &name, page)),
        Request::SkillPropose {
            name,
            description,
            instructions,
        } => task_response(propose_skill(
            hub,
            &job.key,
            name,
            description,
            instructions,
        )),
        Request::SkillRun { skill_id, script } => {
            task_response(hub.run_skill_script(&job.key, skill_id, &script).await)
        }
        // rules-check: allow rust-5-wildcard-arm handle_action sends only the skill variants here
        _ => task_response(Err(anyhow::anyhow!("Not a skill action"))),
    }
}

async fn handle_action(hub: &Hub, job: &AgentJob, request: Request) -> Result<ActionResult> {
    let next = match request {
        Request::Answer { text } => return Ok(ActionResult::Answer(text)),
        Request::List { path, prefix } => {
            list_project_files(&job.folder, path.as_deref(), prefix.as_deref())
                .unwrap_or_else(|error| json!({"error":error.to_string()}).to_string())
        }
        Request::History {
            message_id,
            after_id,
            through_id,
        } => task_response(isolated_history(
            hub, job, message_id, after_id, through_id,
        )?),
        request @ (Request::Skill { .. }
        | Request::SkillDocument { .. }
        | Request::SkillPropose { .. }
        | Request::SkillRun { .. }) => skill_action(hub, job, request).await,
        Request::DigestUpdate { decisions } => {
            task_response(hub.update_digest(&job.key, &decisions))
        }
        Request::SessionHandoff { text } => task_response(hub.save_handoff(&job.key, &text)),
        Request::Read { path } => read_project_file(hub, job, &path)
            .unwrap_or_else(|error| json!({"error":error.to_string()}).to_string()),
        Request::CreateTasks { .. } | Request::UpdateTask { .. } | Request::ReviewTask { .. }
            if job.permission_mode.is_none()
                || hub.active_permission_mode(job.member_id) != job.permission_mode =>
        {
            hub.log_blocked_action(DenialSource::TurnEnded, "Task", job.member_id, job.room_id);
            anyhow::bail!(Declined("Task changes require an active execution turn."));
        }
        // Task authority comes from room membership, independent of project write access.
        Request::CreateTasks { tasks } => {
            task_response(hub.create_software_tasks(&job.key, &tasks))
        }
        Request::UpdateTask {
            task_id,
            state,
            waiting_on,
            note,
            evidence,
        } => task_response(hub.update_task_with_evidence(
            &job.key,
            task_id,
            &state,
            waiting_on.as_deref(),
            note.as_deref(),
            &evidence,
        )),
        Request::ReviewTask {
            task_id,
            round,
            findings,
        } => task_response(hub.review_task(&job.key, task_id, round, &findings)),
        _ if !job.can_write => {
            let tool = if matches!(request, Request::Command { .. }) {
                "Bash"
            } else {
                "Edit"
            };
            hub.log_blocked_action(DenialSource::WritePolicy, tool, job.member_id, job.room_id);
            anyhow::bail!(Declined(
                "This turn does not allow project changes or commands."
            ));
        }
        Request::Command { .. } if job.permission_mode == Some(RoomPermissionMode::Auto) => {
            hub.log_blocked_action(
                DenialSource::WritePolicy,
                "Bash",
                job.member_id,
                job.room_id,
            );
            anyhow::bail!(Declined(
                "Switch to Manual or Accept edits to approve a command."
            ));
        }
        Request::Write { path, content } => {
            apply_edit(hub, job, &path, Some(&content)).await?;
            "Write completed.".into()
        }
        Request::Delete { path } => {
            apply_edit(hub, job, &path, None).await?;
            "Deletion completed.".into()
        }
        Request::Command { script } => run_command(hub, job, &script).await?,
    };
    Ok(ActionResult::NextPrompt(next))
}

impl Request {
    fn activity(&self) -> Option<(&'static str, &str)> {
        match self {
            Self::List { path, .. } => Some(("List", path.as_deref().unwrap_or("."))),
            Self::History { .. } => Some(("hub_history", "Read room history")),
            Self::Skill { .. } => Some(("hub_skill", "Load a skill")),
            Self::SkillDocument { .. } => Some(("hub_skill_document", "Read a skill document")),
            Self::SkillPropose { .. } => Some(("hub_skill_propose", "Propose a skill")),
            Self::SkillRun { script, .. } => Some(("hub_skill_run", script)),
            Self::DigestUpdate { .. } => Some(("hub_digest_update", "Update room decisions")),
            Self::SessionHandoff { .. } => Some(("hub_session_handoff", "Save session handoff")),
            Self::Read { path } => Some(("Read", path)),
            Self::Write { path, .. } => Some(("Write", path)),
            Self::Delete { path } => Some(("Delete", path)),
            Self::Command { script } => Some(("Shell", script)),
            Self::CreateTasks { .. } => Some(("hub_tasks", "Delegate tasks")),
            Self::UpdateTask { state, .. } => Some(("hub_task_update", state)),
            Self::ReviewTask { .. } => Some(("hub_task_review", "Submit independent review")),
            Self::Answer { .. } => None,
        }
    }
}

fn parse_action(response: &str) -> Result<Request> {
    let text = response.trim();
    ensure!(!text.is_empty(), "Empty isolated response");
    if text
        .trim_start_matches('⚠')
        .trim_start()
        .starts_with("Individual quota reached")
    {
        if let Some(seconds) = text
            .split_once("Resets in ")
            .and_then(|(_, duration)| crate::tasks::quota::relative_seconds(duration))
        {
            anyhow::bail!("Antigravity quota reached. Resets in {seconds}s.");
        }
        anyhow::bail!("Antigravity quota reached. Check the signed-in profile with agy usage.");
    }
    let action = text
        .strip_prefix("```json")
        .and_then(|body| body.strip_suffix("```"))
        .map(str::trim)
        .unwrap_or(text);
    if !action.starts_with('{') {
        return Ok(Request::Answer {
            text: text.to_owned(),
        });
    }
    serde_json::from_str(action).context("Invalid isolated action")
}

async fn prompt(rpc: &mut Rpc, session: &str, text: &str) -> Result<(Request, i64)> {
    let id = rpc
        .send(
            "session/prompt",
            json!({
                "sessionId":session,"prompt":[{"type":"text","text":text}]
            }),
        )
        .await?;
    let mut response = String::new();
    loop {
        let message = rpc.recv().await?;
        if message["method"].is_string() {
            if !message["id"].is_null() {
                rpc.reject(&message["id"]).await?;
                continue;
            }
            let params = &message["params"];
            let update = &params["update"];
            if message["method"] == "session/update"
                && params["sessionId"] == session
                && update["sessionUpdate"] == "agent_message_chunk"
                && update["content"]["type"] == "text"
            {
                response.push_str(
                    update["content"]["text"]
                        .as_str()
                        .context("Invalid ACP response")?,
                );
                ensure!(
                    response.len() <= 2 * MAX_FILE_BYTES,
                    "ACP response too large"
                );
            }
        } else if message["id"] == id {
            let result = Rpc::result(message, "session/prompt")?;
            ensure!(
                result["stopReason"] == "end_turn",
                "Incomplete ACP response"
            );
            let tokens =
                crate::text::estimate_tokens(text) + crate::text::estimate_tokens(&response);
            return Ok((parse_action(&response)?, tokens as i64));
        }
    }
}

pub(super) async fn review_turn(
    hub: &Hub,
    job: &AgentJob,
    rpc: &mut Rpc,
    cancel: CancellationToken,
) -> Result<Option<String>> {
    match isolated_turn(hub, job, rpc, &cancel).await {
        Err(error) if error.is::<Declined>() => Ok(Some(format!("BLOCKED: {error}"))),
        result => result,
    }
}

async fn open_isolated_session(
    job: &AgentJob,
    rpc: &mut Rpc,
    resume: Option<&str>,
) -> Result<String> {
    let init = rpc
        .request(
            "initialize",
            json!({"protocolVersion":1,"clientCapabilities":{}}),
        )
        .await?;
    ensure!(init["protocolVersion"] == 1, "Unsupported ACP protocol");
    let mut params = json!({"cwd":worker_home()?,"mcpServers":[]});
    let session = if let Some(id) = resume {
        params["sessionId"] = json!(id);
        rpc.request("session/load", params).await?;
        id.to_owned()
    } else {
        let result = rpc.request("session/new", params).await?;
        result["sessionId"]
            .as_str()
            .context("Missing ACP session")?
            .to_owned()
    };
    for (config, value) in [("model", &job.model), ("thought_level", &job.effort)] {
        if let Some(value) = value {
            rpc.request(
                "session/set_config_option",
                json!({
                    "sessionId":session,"configId":config,"value":value
                }),
            )
            .await?;
        }
    }
    rpc.request(
        "session/set_mode",
        json!({"sessionId":session,"modeId":"default"}),
    )
    .await?;
    Ok(session)
}

/// Opens the session for this isolated turn and records it. The previous session is resumed unless
/// it outgrew the rollover limit. Returns the Antigravity session ID and the ID Strix stores for it.
async fn start_isolated_session(
    hub: &Hub,
    job: &AgentJob,
    rpc: &mut Rpc,
    cancel: &CancellationToken,
) -> Result<(String, String)> {
    let previous_session = crate::agents::isolated_antigravity_session(job);
    let rollover = if previous_session.is_some() {
        crate::agents::oversized_session(
            &hub.conn(),
            job.member_id,
            crate::agents::session_rollover_limit_for,
        )?
    } else {
        None
    };
    let resume = previous_session.filter(|_| rollover.is_none());
    let session = open_isolated_session(job, rpc, resume).await?;
    let session_id = format!("isolated:{session}");
    if resume.is_none() {
        let conn = hub.conn();
        // Restart can leave a previously empty session ID unchanged.
        ensure!(!cancel.is_cancelled(), "Cancelled");
        if let Some(tokens) = rollover {
            crate::agents::replace_large_session(&conn, job, Some(&session_id), tokens)?;
        } else {
            crate::agents::check_current_session(&conn, job)?;
            crate::agents::start_fresh_session(&conn, job.member_id, Some(&session_id))?;
        }
    }
    Ok((session, session_id))
}

async fn isolated_turn(
    hub: &Hub,
    job: &AgentJob,
    rpc: &mut Rpc,
    cancel: &CancellationToken,
) -> Result<Option<String>> {
    let (session, session_id) = start_isolated_session(hub, job, rpc, cancel).await?;
    let policy = match job.permission_mode {
        Some(RoomPermissionMode::Auto) => {
            "Auto. Implement requested ordinary file writes. Commands and deletions are unavailable."
        }
        Some(RoomPermissionMode::Manual) => {
            "Manual. Request each edit and command through Strix for user approval."
        }
        Some(RoomPermissionMode::AcceptEdits) => {
            "Accept edits. Strix applies eligible writes and deletions directly. Commands require approval."
        }
        Some(RoomPermissionMode::FullAccess) => {
            anyhow::bail!("Full access requires a standard Antigravity session")
        }
        None => anyhow::bail!("Missing permission mode"),
    };
    let briefing = hub.preview_isolated_briefing(&job.key)?;
    let task_actions = if job.flow == "labels" {
        r#"Use these actions in place of the Hub tools named in the briefing:
hub_tasks (Master only): {"action":"create_tasks","tasks":[{"ref":"a","label":"Code","title":"Implement","brief":"Details","after":[],"level":"standard","done_when":["State the expected behavior"]}]}
Use after to list prerequisite refs. Do not repeat successful assignments.
hub_task_update: {"action":"update_task","task_id":1,"state":"done","evidence":[{"criterion":1,"detail":"Test command and result"}]}
hub_task_review: {"action":"review_task","task_id":1,"round":1,"findings":["Specific issue at file:line"]}
States: done, waiting (waiting_on user or provider), blocked, cancelled (Master only). Correct errors before reporting success."#
    } else {
        ""
    };
    let digest_action = match hub.member(&job.key) {
        Ok(member) => digest_action_hint(&member),
        Err(_) => {
            tracing::warn!(target: crate::agents::LOG_TARGET,
                room = job.room_id,
                member = job.member_id,
                "Could not load member for the isolated digest hint",
            );
            ""
        }
    };
    let mut text = format!(
        r#"Start a NEW turn. Previous actions have ended. Follow the latest user request in the briefing. {policy}
You are {} in a Strix room. Your local directory is isolated. Use only the Strix action protocol below, never native tools. Reply with exactly one JSON object without markdown. Paths are relative to the project. Strix handles approvals and sends results. Available actions:
{{"action":"list","path":".","prefix":""}}
{{"action":"read","path":"name"}}
Use read for shared text attachments under .strix/files/ too.
For hub_history use {{"action":"history","message_id":1}} for a full message or {{"action":"history","after_id":0,"through_id":10}} for a page. Retrieve omitted requests before answering.
For hub_skill use {{"action":"skill","skill_id":1}}.
For hub_skill_document use {{"action":"skill_document","skill_id":1,"name":"name","page":1}}.
For hub_skill_propose use {{"action":"skill_propose","name":"…","description":"…","instructions":"…"}}.
For hub_skill_run use {{"action":"skill_run","skill_id":1,"script":"name"}}.
{{"action":"write","path":"name","content":"complete text"}}
{{"action":"delete","path":"name"}}
{{"action":"command","script":"PowerShell command"}}
{{"action":"answer","text":"final room message"}}
{task_actions}
{digest_action}{handoff_action}
Room briefing:
{}
Use list to find project files and directories. If a list is truncated, refine the name prefix. If a file is missing, list its parent directory and try another path.
Respond with ONE JSON action now. Only Strix can access project files. Never assume an action from a previous turn succeeded. {policy}"#,
        job.role,
        briefing.text,
        handoff_action = handoff_action_hint(job),
    );
    let mut first_briefing = Some(briefing);
    const MAX_ACTIONS: usize = 24;
    for step in 0..MAX_ACTIONS {
        let (request, tokens) = prompt(rpc, &session, &text).await?;
        hub.note_isolated_session_growth(job.member_id, &session_id, tokens)?;
        if let Some(briefing) = first_briefing.take() {
            hub.acknowledge_isolated_briefing(job.member_id, &session_id, &briefing)?;
        }
        let action_id = step.to_string();
        if let Some((tool, detail)) = request.activity() {
            hub.start_tool_activity(job.member_id, &action_id, tool, detail);
        }
        let result = handle_action(hub, job, request).await;
        hub.finish_tool_activity(job.member_id, &action_id);
        text = match result? {
            ActionResult::Answer(text) => return Ok(Some(text)),
            ActionResult::NextPrompt(text) => text,
        };
        text.push_str(if step + 1 == MAX_ACTIONS {
            "\nAction limit reached. Return only a JSON answer summarizing results and unfinished work. Start the answer with BLOCKED: if incomplete."
        } else {
            "\nReturn the next Strix JSON action or a JSON answer. Do not use native tools."
        });
    }
    // Report the last action without giving the worker another opportunity to mutate state.
    let (response, tokens) = prompt(rpc, &session, &text).await?;
    hub.note_isolated_session_growth(job.member_id, &session_id, tokens)?;
    match response {
        Request::Answer { text } => Ok(Some(text)),
        _ => Ok(Some("BLOCKED: Isolated action limit reached.".into())),
    }
}

#[cfg(test)]
mod tests;
