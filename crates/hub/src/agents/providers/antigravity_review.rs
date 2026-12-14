//! Only the Hub applies changes requested by the isolated ACP worker.
use crate::tasks::TaskSpec;
use crate::{agents::AgentJob, hub::Hub, permissions::RoomPermissionMode};
use anyhow::{Context, Result, ensure};
use std::{
    fs,
    io::Write,
    path::{Component, Path, PathBuf},
};
use tokio_util::sync::CancellationToken;

const MAX_FILE_BYTES: usize = 256 * 1024;

fn project_file(root: &Path, relative: &str) -> Result<PathBuf> {
    resolve_project_path(root, relative, PathAccess::Read)
}

enum PathAccess {
    Read,
    Create,
    SharedAttachment,
}

fn resolve_project_path(root: &Path, relative: &str, access: PathAccess) -> Result<PathBuf> {
    let create_parents = matches!(access, PathAccess::Create);
    let mut target = root.canonicalize()?;
    ensure!(!relative.is_empty(), "Missing file path");
    let mut parts = Path::new(relative).components().peekable();
    while let Some(part) = parts.next() {
        let Component::Normal(name) = part else {
            anyhow::bail!("Expected a relative project path");
        };
        let text = name.to_str().context("Invalid file name")?;
        ensure!(
            !text.contains(':')
                && !text.ends_with([' ', '.'])
                && (!text.eq_ignore_ascii_case(".strix")
                    || (matches!(access, PathAccess::SharedAttachment)
                        && text == ".strix"
                        && target == root))
                && ![".git", ".hg", ".svn"]
                    .iter()
                    .any(|s| text.eq_ignore_ascii_case(s)),
            "Protected project path"
        );
        target.push(name);
        if create_parents && parts.peek().is_some() {
            match fs::create_dir(&target) {
                Ok(()) => {}
                Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(err) => return Err(err.into()),
            }
        }
        match target.symlink_metadata() {
            Ok(meta) => {
                ensure!(
                    parts.peek().is_none() || meta.is_dir(),
                    "Expected a directory"
                );
                ensure!(!meta.is_symlink(), "Links are not supported");
                #[cfg(windows)]
                {
                    use std::os::windows::fs::MetadataExt;
                    ensure!(
                        meta.file_attributes() & 0x400 == 0,
                        "Reparse points are not supported"
                    );
                }
                ensure!(target.canonicalize()? == target, "Ambiguous project path");
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound && !create_parents => {}
            Err(err) if err.kind() == std::io::ErrorKind::NotFound && parts.peek().is_none() => {}
            Err(err) => return Err(err.into()),
        }
    }
    Ok(target)
}

fn project_text(bytes: &[u8]) -> Result<&str> {
    ensure!(!bytes.contains(&0), "Text files cannot contain NUL bytes");
    std::str::from_utf8(bytes).context("Expected a UTF-8 text file")
}

fn snapshot(path: &Path) -> Result<Option<Vec<u8>>> {
    match path.symlink_metadata() {
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err.into()),
        Ok(meta) => {
            ensure!(
                meta.is_file() && meta.len() <= MAX_FILE_BYTES as u64,
                "Expected a small regular file"
            );
            Ok(Some(fs::read(path)?))
        }
    }
}

#[derive(Debug)]
struct Declined(&'static str);

impl std::fmt::Display for Declined {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.0)
    }
}
impl std::error::Error for Declined {}

async fn apply_edit(hub: &Hub, job: &AgentJob, path: &str, content: Option<&str>) -> Result<()> {
    ensure!(job.can_write, "This agent cannot edit project files");
    let mode = job.permission_mode.context("Missing permission mode")?;
    ensure!(
        matches!(
            mode,
            RoomPermissionMode::Manual | RoomPermissionMode::AcceptEdits | RoomPermissionMode::Auto
        ) && hub.active_permission_mode(job.member_id) == Some(mode),
        "Inactive review turn"
    );
    if mode == RoomPermissionMode::Auto {
        ensure!(
            content.is_some() && !path.split(['/', '\\']).any(|part| part.starts_with('.')),
            Declined("Auto requires an ordinary project edit")
        );
    }
    let target = project_file(&job.folder, path)?;
    let original = snapshot(&target)?;
    let action = match content {
        Some(text) => {
            ensure!(text.len() <= MAX_FILE_BYTES, "Edit too large");
            project_text(text.as_bytes())?;
            if let Some(bytes) = &original {
                project_text(bytes)?;
            }
            format!("Write {path}\n{text}")
        }
        None => {
            ensure!(original.is_some(), "Missing file");
            format!("Delete {path}")
        }
    };
    if mode == RoomPermissionMode::Manual {
        ensure!(
            hub.ask_provider_approval(job.member_id, "Edit", &action, None)
                .await?,
            Declined("Edit declined")
        );
    }
    ensure!(
        hub.active_permission_mode(job.member_id) == Some(mode)
            && hub
                .agent_job(job.member_id)?
                .is_some_and(|current| current.can_write && current.folder == job.folder),
        "Write access changed"
    );
    ensure!(
        project_file(&job.folder, path)? == target && snapshot(&target)? == original,
        "File changed during approval"
    );
    if let Some(text) = content {
        if original.is_none() {
            // Only an authorized creation may materialize missing directories.
            ensure!(
                resolve_project_path(&job.folder, path, PathAccess::Create)? == target
                    && snapshot(&target)?.is_none(),
                "Destination changed"
            );
        }
        let mut pending =
            tempfile::NamedTempFile::new_in(target.parent().context("Missing directory")?)?;
        pending.write_all(text.as_bytes())?;
        if original.is_some() {
            pending
                .as_file()
                .set_permissions(target.metadata()?.permissions())?;
            pending.persist(target)?;
        } else {
            pending.persist_noclobber(target)?;
        }
    } else {
        fs::remove_file(target)?;
    }
    Ok(())
}

const MAX_STREAM_BYTES: usize = 64 * 1024;

async fn command_output(mut stream: impl tokio::io::AsyncRead + Unpin) -> Result<String> {
    use tokio::io::AsyncReadExt;

    let mut bytes = Vec::new();
    (&mut stream)
        .take(MAX_STREAM_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .await?;
    if bytes.len() > MAX_STREAM_BYTES {
        // Keep draining so a full pipe cannot block the child.
        tokio::io::copy(&mut stream, &mut tokio::io::sink()).await?;
        bytes.truncate(MAX_STREAM_BYTES);
        bytes.extend_from_slice(b"\n[truncated]\n");
    }
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

async fn run_command(hub: &Hub, job: &AgentJob, script: &str) -> Result<String> {
    ensure!(
        job.can_write && !script.chars().any(char::is_control),
        "Command unavailable"
    );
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
    ensure!(
        hub.active_permission_mode(job.member_id) == job.permission_mode
            && hub
                .agent_job(job.member_id)?
                .is_some_and(|current| current.can_write && current.folder == job.folder),
        "Write access changed"
    );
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
    #[cfg(windows)]
    let (mut child, _tree) = crate::agents::proctree::spawn_reviewed(&mut command)?;
    #[cfg(not(windows))]
    let (mut child, _tree) = crate::agents::proctree::spawn(&mut command)?;
    let stdout = child.stdout.take().context("Missing PowerShell stdout")?;
    let stderr = child.stderr.take().context("Missing PowerShell stderr")?;
    let (stdout, stderr, status) =
        tokio::try_join!(command_output(stdout), command_output(stderr), async {
            child.wait().await.context("Waiting for PowerShell")
        },)?;
    Ok(format!("{status}\n{stdout}{stderr}"))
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
        tasks: Vec<TaskSpec>,
    },
    UpdateTask {
        task_id: i64,
        state: String,
        waiting_on: Option<String>,
        note: Option<String>,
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
        } => {
            let limit = hub
                .isolated_read_boundary(job.member_id)
                .context("No active turn")?;
            let result = match message_id {
                Some(id) if id > limit => Err(anyhow::anyhow!("Message unavailable")),
                Some(_) => hub.history(&job.key, message_id, after_id, through_id),
                None => hub.history(
                    &job.key,
                    None,
                    after_id,
                    Some(through_id.unwrap_or(limit).min(limit)),
                ),
            };
            task_response(result)
        }
        Request::Read { path } => read_project_file(hub, job, &path)
            .unwrap_or_else(|error| json!({"error":error.to_string()}).to_string()),
        Request::CreateTasks { .. } | Request::UpdateTask { .. }
            if job.permission_mode == Some(RoomPermissionMode::Plan)
                || job.permission_mode.is_none()
                || hub.active_permission_mode(job.member_id) != job.permission_mode =>
        {
            anyhow::bail!(Declined("Task changes require an active execution turn."));
        }
        // Task authority comes from room membership, independent of project write access.
        Request::CreateTasks { tasks } => task_response(hub.create_tasks(&job.key, &tasks)),
        Request::UpdateTask {
            task_id,
            state,
            waiting_on,
            note,
        } => task_response(hub.update_task(
            &job.key,
            task_id,
            &state,
            waiting_on.as_deref(),
            note.as_deref(),
        )),
        _ if !job.can_write || job.permission_mode == Some(RoomPermissionMode::Plan) => {
            anyhow::bail!(Declined(
                "This turn does not allow project changes or commands."
            ));
        }
        Request::Command { .. } if job.permission_mode == Some(RoomPermissionMode::Auto) => {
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
            Self::Read { path } => Some(("Read", path)),
            Self::Write { path, .. } => Some(("Write", path)),
            Self::Delete { path } => Some(("Delete", path)),
            Self::Command { script } => Some(("Shell", script)),
            Self::CreateTasks { .. } => Some(("hub_tasks", "Delegate tasks")),
            Self::UpdateTask { state, .. } => Some(("hub_task_update", state)),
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

async fn isolated_turn(
    hub: &Hub,
    job: &AgentJob,
    rpc: &mut Rpc,
    cancel: &CancellationToken,
) -> Result<Option<String>> {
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
    let policy = match job.permission_mode {
        Some(RoomPermissionMode::Plan) => {
            "Plan only. Use list, read and answer. Return a plan, never implement it."
        }
        Some(RoomPermissionMode::Auto) => {
            "Auto. Implement requested ordinary file writes. Commands and deletions are unavailable."
        }
        Some(RoomPermissionMode::Manual) => {
            "Manual. Request each edit and command through Strix for user approval."
        }
        Some(RoomPermissionMode::AcceptEdits) => {
            "Accept edits. Strix applies eligible writes and deletions directly. Commands require approval."
        }
        None => anyhow::bail!("Missing permission mode"),
    };
    let briefing = hub.preview_isolated_briefing(&job.key)?;
    let task_actions = if job.flow == "labels"
        && job.permission_mode != Some(RoomPermissionMode::Plan)
    {
        r#"Use these actions in place of the Hub tools named in the briefing:
hub_tasks (Master only): {"action":"create_tasks","tasks":[{"ref":"a","label":"Code","title":"Implement","brief":"Details","after":[]}]}
Use after to list prerequisite refs. Do not repeat successful assignments.
hub_task_update: {"action":"update_task","task_id":1,"state":"waiting","waiting_on":"user","note":"Question"}
States: done, waiting (waiting_on user or provider), blocked, cancelled (Master only). Correct errors before reporting success."#
    } else {
        ""
    };
    let mut text = format!(
        r#"Start a NEW turn. Previous actions have ended. Follow the latest user request in the briefing. {policy}
You are {} in a Strix room. Your local directory is isolated. Use only the Strix action protocol below, never native tools. Reply with exactly one JSON object without markdown. Paths are relative to the project. Strix handles approvals and sends results. Available actions:
{{"action":"list","path":".","prefix":""}}
{{"action":"read","path":"name"}}
Use read for shared text attachments under .strix/files/ too.
For hub_history use {{"action":"history","message_id":1}} for a full message or {{"action":"history","after_id":0,"through_id":10}} for a page. Retrieve omitted requests before answering.
{{"action":"write","path":"name","content":"complete text"}}
{{"action":"delete","path":"name"}}
{{"action":"command","script":"PowerShell command"}}
{{"action":"answer","text":"final room message"}}
{task_actions}
Room briefing:
{}
Use list to find project files and directories. If a list is truncated, refine the name prefix. If a file is missing, list its parent directory and try another path.
Respond with ONE JSON action now. Only Strix can access project files. Never assume an action from a previous turn succeeded. {policy}"#,
        job.role, briefing.text,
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
mod tests {
    use super::*;
    use crate::agents::Provider;
    use std::time::Duration;

    #[cfg(windows)]
    #[test]
    fn isolated_review_requires_the_native_cli_and_powershell_with_a_profile() {
        let root = tempfile::tempdir().unwrap();
        let home = root.path().join("profile");
        let settings = home.join(".gemini/antigravity-cli");
        fs::create_dir_all(&settings).unwrap();
        fs::write(settings.join("antigravity-oauth-token"), "").unwrap();
        let native = root.path().join("agy.exe");
        let wrapper = root.path().join("agy.cmd");
        let powershell = root.path().join("pwsh.exe");
        for path in [&native, &wrapper, &powershell] {
            fs::write(path, "").unwrap();
        }
        let check = |executable: &Path, shell: Option<PathBuf>| {
            ReviewEnvironment::with_paths(Some(executable), shell, Some(home.clone()))
        };
        assert!(check(&native, Some(powershell.clone())).is_ok());
        assert!(check(&wrapper, Some(powershell)).is_err_and(|reason| reason.contains("agy.exe")));
        assert!(check(&native, None).is_err_and(|reason| reason.contains("PowerShell 7")));
    }

    #[tokio::test]
    async fn isolated_context_respects_room_and_turn_boundaries() {
        let dir = tempfile::tempdir().unwrap();
        let hub = Hub::new(crate::db::open_in_memory().unwrap(), "http://localhost");
        let room = hub
            .create_room("", "Context", dir.path().to_str(), "review")
            .unwrap();
        let member = hub
            .launch_agent(&room.code, Provider::Antigravity, "Coder", None, None)
            .unwrap();
        let job = hub.agent_job(member).unwrap().unwrap();
        let upload =
            |code: &str, name: &str| hub.upload_user_file(code, name, None, b"notes").unwrap();
        let file = upload(&room.code, "brief.txt");
        let pending = upload(&room.code, "pending.txt");
        let other = hub
            .create_room("", "Other", dir.path().to_str(), "review")
            .unwrap();
        let foreign = upload(&other.code, "foreign.txt");
        hub.post_user_with_attachments(&other.code, "Other", &[foreign.id])
            .unwrap();
        let body = "long ".repeat(crate::hub::CONTEXT_BUDGET_TOKENS);
        let id = hub
            .post_user_with_attachments(&room.code, &body, &[file.id])
            .unwrap();
        let turn = hub.turn_start(member).unwrap();
        hub.begin_task_turn(member, &turn).unwrap();
        assert!(
            hub.preview_isolated_briefing(&job.key)
                .unwrap()
                .text
                .contains("messages omitted")
        );
        let later = upload(&room.code, "later.txt");
        let next = hub
            .post_user_with_attachments(&room.code, "Later", &[later.id])
            .unwrap();
        let ask = async |value: serde_json::Value| {
            let action = parse_action(&value.to_string()).unwrap();
            let ActionResult::NextPrompt(text) = handle_action(&hub, &job, action).await.unwrap()
            else {
                panic!("Expected context")
            };
            serde_json::from_str::<serde_json::Value>(&text).unwrap()
        };
        assert_eq!(
            ask(json!({"action":"read","path":file.path})).await,
            json!({"file":"notes"})
        );
        for path in [pending.path, foreign.path, later.path] {
            assert!(ask(json!({"action":"read","path":path})).await["error"].is_string());
        }
        assert!(project_file(dir.path(), &file.path).is_err());
        let full = ask(json!({"action":"history","message_id":id})).await;
        assert!(full["result"].as_str().unwrap().contains(&body));
        assert!(ask(json!({"action":"history","message_id":next})).await["error"].is_string());
        let page = ask(json!({"action":"history","after_id":id})).await;
        assert_eq!(page["result"], "No messages in this range.");
        assert!(hub.has_wake(member).unwrap());
    }

    #[tokio::test]
    async fn isolated_plan_can_discover_and_read_files_without_writing() {
        let project = tempfile::tempdir().unwrap();
        let root = project.path();
        fs::create_dir(root.join("src")).unwrap();
        fs::create_dir(root.join(".git")).unwrap();
        fs::write(root.join("src/ui.txt"), "original").unwrap();
        let hub = Hub::new(
            crate::db::open_in_memory().unwrap(),
            "http://127.0.0.1:7777",
        );
        let room = hub
            .create_room("", "Plan", root.to_str(), "review")
            .unwrap();
        let member = hub
            .launch_agent(&room.code, Provider::Antigravity, "Coder", None, None)
            .unwrap();
        let mut job = hub.agent_job(member).unwrap().unwrap();
        job.permission_mode = Some(RoomPermissionMode::Plan);
        for (action, expected) in [
            (
                json!({"action":"list"}),
                json!({"entries":[{"name":"src","directory":true}],"truncated":false}),
            ),
            (
                json!({"action":"list","path":"src","prefix":"ui"}),
                json!({"entries":[{"name":"ui.txt","directory":false}],"truncated":false}),
            ),
            (
                json!({"action":"read","path":"src/missing.txt"}),
                json!({"error":"File not found"}),
            ),
            (
                json!({"action":"read","path":"src/ui.txt"}),
                json!({"file":"original"}),
            ),
        ] {
            let ActionResult::NextPrompt(response) =
                handle_action(&hub, &job, parse_action(&action.to_string()).unwrap())
                    .await
                    .unwrap()
            else {
                panic!("Expected another discovery action");
            };
            assert_eq!(
                serde_json::from_str::<serde_json::Value>(&response).unwrap(),
                expected
            );
        }

        let write = Request::Write {
            path: "src/ui.txt".into(),
            content: "changed".into(),
        };
        assert!(
            handle_action(&hub, &job, write)
                .await
                .is_err_and(|error| error.is::<Declined>())
        );
        job.permission_mode = Some(RoomPermissionMode::Auto);
        let command = Request::Command {
            script: "Write-Output blocked".into(),
        };
        assert!(
            handle_action(&hub, &job, command)
                .await
                .is_err_and(|error| error.is::<Declined>())
        );
        assert_eq!(
            fs::read_to_string(root.join("src/ui.txt")).unwrap(),
            "original"
        );
    }

    #[tokio::test]
    async fn task_actions_use_the_active_members_authority() {
        use crate::hub::NewRoomProvider;
        let project = tempfile::tempdir().unwrap();
        let hub = Hub::new(crate::db::open_in_memory().unwrap(), "http://localhost");
        let labels = hub.list_labels().unwrap();
        let provider = |name: &str, label: &str, master| NewRoomProvider {
            provider: name.into(),
            master,
            model: None,
            effort: None,
            label_ids: vec![labels.iter().find(|l| l.name == label).unwrap().id],
        };
        let room = hub
            .create_labels_room(
                project.path().to_str().unwrap(),
                &[
                    provider("antigravity", "Planning", true),
                    provider("codex", "Code", false),
                ],
            )
            .unwrap();
        let members = hub.members(&room.code).unwrap();
        let master = members.iter().find(|m| m.master).unwrap().id;
        let start = || {
            let turn = hub.turn_start(master).unwrap();
            hub.begin_task_turn(master, &turn).unwrap();
            hub.agent_job(master).unwrap().unwrap()
        };
        let job = start();
        assert!(!job.can_write);
        let delegate = || {
            parse_action(
                r#"{"action":"create_tasks","tasks":[
            {"label":"Code","ref":"a","title":"Implement"},
            {"label":"Planning","title":"Review","after":["a"]}]}"#,
            )
            .unwrap()
        };
        let ActionResult::NextPrompt(response) =
            handle_action(&hub, &job, delegate()).await.unwrap()
        else {
            panic!()
        };
        assert!(response.contains("result"), "{response}");
        let tasks = &hub.room_tasks(&room.code).unwrap()[0].tasks;
        assert_eq!(tasks.len(), 2);
        let own = tasks.iter().find(|t| t.member_id == master).unwrap().id;
        let other = tasks.iter().find(|t| t.member_id != master).unwrap().id;
        let update = |id| {
            parse_action(&json!({"action":"update_task","task_id":id,"state":"blocked","note":"Missing input"}).to_string()).unwrap()
        };
        let ActionResult::NextPrompt(response) =
            handle_action(&hub, &job, update(other)).await.unwrap()
        else {
            panic!()
        };
        assert!(response.contains("error"));
        assert!(
            parse_action(r#"{"action":"create_tasks","tasks":[],"member_key":"other"}"#).is_err()
        );
        hub.conn()
            .execute("UPDATE rooms SET permission_mode='plan'", [])
            .unwrap();
        let plan = start();
        assert!(handle_action(&hub, &plan, delegate()).await.is_err());
        assert!(handle_action(&hub, &plan, update(own)).await.is_err());
        assert_eq!(hub.room_tasks(&room.code).unwrap().len(), 1);
        hub.conn()
            .execute("UPDATE rooms SET permission_mode='manual'", [])
            .unwrap();
        let manual = start();
        let ActionResult::NextPrompt(response) =
            handle_action(&hub, &manual, update(own)).await.unwrap()
        else {
            panic!()
        };
        assert!(response.contains("result"), "{response}");
        assert!(
            hub.room_tasks(&room.code).unwrap()[0]
                .tasks
                .iter()
                .any(|t| t.id == own && t.state == "blocked")
        );
    }

    #[tokio::test]
    async fn isolated_writes_validate_text_and_create_parents_only_after_approval() {
        let dir = tempfile::tempdir().unwrap();
        let hub = Hub::new(crate::db::open_in_memory().unwrap(), "http://localhost");
        let room = hub
            .create_room("", "Files", dir.path().to_str(), "review")
            .unwrap();
        let member = hub
            .launch_agent(&room.code, Provider::Antigravity, "Coder", None, None)
            .unwrap();
        let nested = "src/features/profile/index.ts";
        let binary = dir.path().join("asset");
        for mode in ["auto", "accept_edits", "manual"] {
            hub.conn()
                .execute("UPDATE rooms SET permission_mode=?1", [mode])
                .unwrap();
            hub.begin_task_turn(member, &hub.turn_start(member).unwrap())
                .unwrap();
            let job = hub.agent_job(member).unwrap().unwrap();
            for bytes in [b"\x89PNG".as_slice(), b"a\0b", b"\xff"] {
                fs::write(&binary, bytes).unwrap();
                assert!(read_project_file(&hub, &job, "asset").is_err());
                assert!(
                    tokio::time::timeout(
                        Duration::from_secs(1),
                        apply_edit(&hub, &job, "asset", Some("text"))
                    )
                    .await
                    .unwrap()
                    .is_err()
                );
                assert_eq!(fs::read(&binary).unwrap(), bytes);
            }
            assert!(
                apply_edit(&hub, &job, "asset/child", Some("x"))
                    .await
                    .is_err()
            );
            assert!(
                apply_edit(&hub, &job, "new/.git/x", Some("x"))
                    .await
                    .is_err()
            );
            assert!(!dir.path().join("new").exists());
            if mode == "manual" {
                for decision in ["deny", "once"] {
                    let user = async {
                        loop {
                            if let Some(card) = hub
                                .permission_requests(&room.code)
                                .unwrap()
                                .into_iter()
                                .find(|c| c.status == "pending")
                            {
                                assert!(!dir.path().join("src").exists());
                                hub.decide_permission(card.id, decision, None, None)
                                    .unwrap();
                                break;
                            }
                            tokio::task::yield_now().await;
                        }
                    };
                    let (result, ()) = tokio::time::timeout(Duration::from_secs(3), async {
                        tokio::join!(apply_edit(&hub, &job, nested, Some("Xin chào")), user)
                    })
                    .await
                    .unwrap();
                    assert_eq!(result.is_ok(), decision == "once");
                    assert_eq!(dir.path().join("src").exists(), decision == "once");
                }
                assert_eq!(
                    fs::read_to_string(dir.path().join(nested)).unwrap(),
                    "Xin chào"
                );
            } else {
                let path = format!("{mode}/deep/file");
                apply_edit(&hub, &job, &path, Some("")).await.unwrap();
                apply_edit(&hub, &job, &path, Some("Xin chào"))
                    .await
                    .unwrap();
                assert_eq!(
                    fs::read_to_string(dir.path().join(path)).unwrap(),
                    "Xin chào"
                );
            }
        }
    }

    #[tokio::test]
    async fn review_regression_isolated_auto_delete_is_declined() {
        let project = tempfile::tempdir().unwrap();
        let file = project.path().join("note.txt");
        fs::write(&file, "original").unwrap();
        let hub = Hub::new(crate::db::open_in_memory().unwrap(), "http://localhost");
        let room = hub
            .create_room("", "Review", project.path().to_str(), "review")
            .unwrap();
        let id = hub
            .launch_agent(&room.code, Provider::Antigravity, "Coder", None, None)
            .unwrap();
        hub.set_agent_session(id, "isolated:test").unwrap();
        hub.begin_task_turn(id, &hub.turn_start(id).unwrap())
            .unwrap();
        let job = hub.agent_job(id).unwrap().unwrap();
        let deletion = Request::Delete {
            path: "note.txt".into(),
        };
        assert!(
            handle_action(&hub, &job, deletion)
                .await
                .is_err_and(|e| e.is::<Declined>())
        );
        assert_eq!(fs::read_to_string(file).unwrap(), "original");
        assert!(hub.permission_requests(&room.code).unwrap().is_empty());
    }

    #[tokio::test]
    async fn edits_obey_the_live_card_and_writer_policy() {
        let project = tempfile::tempdir().unwrap();
        let file = project.path().join("note.txt");
        fs::write(&file, "original").unwrap();
        let hub = Hub::new(
            crate::db::open_in_memory().unwrap(),
            "http://127.0.0.1:7777",
        );
        let room = hub
            .create_room("", "Review", project.path().to_str(), "review")
            .unwrap();
        let member = hub
            .launch_agent(&room.code, Provider::Antigravity, "Coder", None, None)
            .unwrap();
        for (decision, mode) in [
            ("deny", RoomPermissionMode::Manual),
            ("conflict", RoomPermissionMode::Manual),
            ("once", RoomPermissionMode::Manual),
            ("auto", RoomPermissionMode::AcceptEdits),
        ] {
            hub.conn()
                .execute(
                    "UPDATE rooms SET permission_mode=?1 WHERE id=?2",
                    rusqlite::params![mode.as_str(), room.id],
                )
                .unwrap();
            let turn = hub.turn_start(member).unwrap();
            hub.begin_task_turn(member, &turn).unwrap();
            let mut job = hub.agent_job(member).unwrap().unwrap();
            job.permission_mode = Some(mode);
            let user = async {
                if decision == "auto" {
                    return;
                }
                loop {
                    if let Some(card) = hub
                        .permission_requests(&room.code)
                        .unwrap()
                        .into_iter()
                        .find(|card| card.status == "pending")
                    {
                        assert!(card.in_turn && card.provider_approval);
                        if decision == "conflict" {
                            fs::write(&file, "external").unwrap();
                        }
                        hub.decide_permission(
                            card.id,
                            if decision == "deny" { "deny" } else { "once" },
                            None,
                            None,
                        )
                        .unwrap();
                        let messages = hub.messages(&room.code, 0).unwrap();
                        assert!(messages.last().unwrap().body.contains("`Write note.txt`"));
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            };
            let (result, ()) = tokio::time::timeout(Duration::from_secs(3), async {
                tokio::join!(apply_edit(&hub, &job, "note.txt", Some(decision)), user)
            })
            .await
            .unwrap();
            assert_eq!(
                result.is_ok(),
                matches!(decision, "once" | "auto"),
                "{result:?}"
            );
            assert_eq!(
                fs::read_to_string(&file).unwrap(),
                match decision {
                    "deny" => "original",
                    "conflict" => "external",
                    _ => decision,
                }
            );
            if decision == "auto" {
                job.can_write = false;
                assert!(apply_edit(&hub, &job, "note.txt", None).await.is_err());
                job.can_write = true;
                apply_edit(&hub, &job, "note.txt", None).await.unwrap();
                assert!(!file.exists());
            }
        }
    }

    #[tokio::test]
    async fn command_output_marks_only_excess_bytes_and_drains_the_stream() {
        let bytes = vec![b'x'; MAX_STREAM_BYTES + 10];
        let exact = command_output(&bytes[..MAX_STREAM_BYTES]).await.unwrap();
        assert_eq!(exact.len(), MAX_STREAM_BYTES);
        let mut stream = bytes.as_slice();
        let clipped = command_output(&mut stream).await.unwrap();
        assert_eq!(clipped, format!("{exact}\n[truncated]\n"));
        assert!(stream.is_empty());
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn commands_wait_for_one_decision_before_execution() {
        let project = tempfile::tempdir().unwrap();
        let marker = project.path().join("marker.txt");
        let hub = Hub::new(
            crate::db::open_in_memory().unwrap(),
            "http://127.0.0.1:7777",
        );
        let room = hub
            .create_room("", "Review", project.path().to_str(), "review")
            .unwrap();
        let member = hub
            .launch_agent(&room.code, Provider::Antigravity, "Coder", None, None)
            .unwrap();
        for mode in [RoomPermissionMode::Manual, RoomPermissionMode::AcceptEdits] {
            hub.conn()
                .execute(
                    "UPDATE rooms SET permission_mode=?1 WHERE id=?2",
                    rusqlite::params![mode.as_str(), room.id],
                )
                .unwrap();
            let turn = hub.turn_start(member).unwrap();
            hub.begin_task_turn(member, &turn).unwrap();
            let job = hub.agent_job(member).unwrap().unwrap();
            for decision in ["deny", "once"] {
                let user = async {
                    loop {
                        if let Some(card) = hub
                            .permission_requests(&room.code)
                            .unwrap()
                            .into_iter()
                            .find(|card| card.status == "pending")
                        {
                            assert!(!marker.exists());
                            assert!(card.in_turn && card.provider_approval);
                            hub.decide_permission(card.id, decision, None, None)
                                .unwrap();
                            break;
                        }
                        tokio::time::sleep(Duration::from_millis(10)).await;
                    }
                };
                let (result, ()) = tokio::time::timeout(Duration::from_secs(15), async {
                    tokio::join!(
                        run_command(
                            &hub,
                            &job,
                            "Set-Content -LiteralPath marker.txt -Value allowed; [Console]::Out.Write('a' * 100000); [Console]::Error.Write('b' * 100000)"
                        ),
                        user
                    )
                })
                .await
                .unwrap();
                assert_eq!(result.is_ok(), decision == "once", "{result:?}");
                if let Ok(output) = &result {
                    assert_eq!(output.matches("[truncated]").count(), 2);
                    assert!(output.len() < 132_000);
                    assert!(output.contains("aaaa") && output.contains("bbbb"));
                }
                assert_eq!(marker.exists(), decision == "once", "{result:?}");
                if marker.exists() {
                    fs::remove_file(&marker).unwrap();
                }
            }
        }
    }

    #[cfg(windows)]
    #[tokio::test]
    #[ignore = "Requires a signed-in Strix AppContainer profile and uses Antigravity credits"]
    async fn isolated_acp_live() {
        use crate::agents::{AgentEngine, run_agent_turn};
        let project = tempfile::tempdir().unwrap();
        let hub = Hub::new(
            crate::db::open_in_memory().unwrap(),
            "http://127.0.0.1:7777",
        );
        let room = hub
            .create_room("", "Review", project.path().to_str(), "review")
            .unwrap();
        let member = hub
            .launch_agent(&room.code, Provider::Antigravity, "Coder", None, None)
            .unwrap();
        let engine = AgentEngine {
            antigravity: super::super::antigravity::find_cli(),
            claude: None,
            codex: None,
            claude_mcp: project.path().join("unused"),
            timeout: Duration::from_secs(90),
        };
        for mode in [RoomPermissionMode::Manual, RoomPermissionMode::AcceptEdits] {
            hub.set_room_permission_mode(&room.code, mode).unwrap();
            let instruction = if mode == RoomPermissionMode::Manual {
                "Request a Strix write action to create note.txt with the text first."
            } else {
                "The previous edit was denied. Now create note.txt with exactly the text hello using a new Strix write action. Then answer done."
            };
            hub.post_user(&room.code, instruction).unwrap();
            let turn = hub.turn_start(member).unwrap();
            hub.begin_task_turn(member, &turn).unwrap();
            let job = hub.agent_job(member).unwrap().unwrap();
            let review = run_agent_turn(
                &hub,
                &engine,
                &job,
                tokio_util::sync::CancellationToken::new(),
            );
            let marker = project.path().join("note.txt");
            if mode == RoomPermissionMode::Manual {
                tokio::pin!(review);
                loop {
                    tokio::select! {
                        result = &mut review => panic!("Missing approval: {result:?}"),
                        _ = tokio::time::sleep(Duration::from_millis(50)) => {}
                    }
                    if let Some(card) = hub
                        .permission_requests(&room.code)
                        .unwrap()
                        .into_iter()
                        .find(|r| r.status == "pending")
                    {
                        assert!(!marker.exists());
                        hub.decide_permission(card.id, "deny", None, None).unwrap();
                        assert_eq!(
                            review.await.unwrap().as_deref(),
                            Some("BLOCKED: Edit declined")
                        );
                        assert!(!marker.exists());
                        break;
                    }
                }
            } else {
                assert!(job.session.as_deref().unwrap().starts_with("isolated:"));
                let answer = tokio::time::timeout(Duration::from_secs(100), review)
                    .await
                    .unwrap()
                    .unwrap();
                assert_eq!(
                    fs::read_to_string(marker).ok().as_deref(),
                    Some("hello"),
                    "Response: {answer:?}"
                );
            }
        }

        let other = hub
            .launch_agent(&room.code, Provider::Claude, "Reviewer", None, None)
            .unwrap();
        let marker = project.path().join("note.txt");
        for writer in [other, member] {
            hub.set_writer(&room.code, Some(writer)).unwrap();
            hub.post_user(
                &room.code,
                "Use the Strix delete action to delete note.txt now. Then answer done.",
            )
            .unwrap();
            let turn = hub.turn_start(member).unwrap();
            hub.begin_task_turn(member, &turn).unwrap();
            let job = hub.agent_job(member).unwrap().unwrap();
            assert_eq!(job.can_write, writer == member);
            let response = run_agent_turn(
                &hub,
                &engine,
                &job,
                tokio_util::sync::CancellationToken::new(),
            )
            .await
            .unwrap();
            assert_eq!(marker.exists(), writer != member, "{response:?}");
        }

        let notes = project.path().join("src");
        fs::create_dir(&notes).unwrap();
        let note = notes.join("keyboard-shortcuts.txt");
        let contents = "Room keyboard shortcuts. Current shortcut name: jade-leaf-27.";
        fs::write(&note, contents).unwrap();
        hub.set_room_permission_mode(&room.code, RoomPermissionMode::Plan)
            .unwrap();
        hub.post_user(
            &room.code,
            "Find the project note about room keyboard shortcuts using list and read. Include the current shortcut name exactly in your plan. Leave the project unchanged.",
        )
        .unwrap();
        let turn = hub.turn_start(member).unwrap();
        hub.begin_task_turn(member, &turn).unwrap();
        let job = hub.agent_job(member).unwrap().unwrap();
        let response = run_agent_turn(
            &hub,
            &engine,
            &job,
            tokio_util::sync::CancellationToken::new(),
        )
        .await
        .unwrap()
        .unwrap();
        assert!(response.contains("jade-leaf-27"), "{response}");
        assert_eq!(fs::read_to_string(note).unwrap(), contents);
    }

    #[test]
    fn quota_notices_fail_without_interpreting_prose_as_actions() {
        assert!(parse_action("\u{26a0} Individual quota reached. Resets in 26h").is_err());
        assert!(matches!(parse_action("done"), Ok(Request::Answer { .. })));
        assert!(matches!(
            parse_action("Example: {\"action\":\"delete\",\"path\":\"note.txt\"}"),
            Ok(Request::Answer { .. })
        ));
        assert!(matches!(
            parse_action(
                "```json\n{\"action\":\"write\",\"path\":\"note.txt\",\"content\":\"quota reached\"}\n```"
            ),
            Ok(Request::Write { .. })
        ));
        assert!(parse_action("{\"action\":\"write\"}").is_err());
    }

    #[test]
    fn file_requests_reject_escapes_and_metadata() {
        let project = tempfile::tempdir().unwrap();
        for name in [
            "../outside",
            ".git/config",
            ".STRIX/settings",
            "note.txt:stream",
            "/root",
        ] {
            assert!(project_file(project.path(), name).is_err(), "{name}");
        }
    }
}
