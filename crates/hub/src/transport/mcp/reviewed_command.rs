use std::{path::PathBuf, time::Duration};

use anyhow::{Context, Result, anyhow, ensure};
use tokio_util::sync::CancellationToken;

use super::CommandReq;
#[cfg(windows)]
use crate::agents::{execute_powershell, powershell_path};
use crate::permissions::DenialSource;
use crate::{agents::Provider, hub::Hub, permissions::RoomPermissionMode};

const COMMAND_TIMEOUT: Duration = Duration::from_secs(120);
// Leave space for Base64-encoded UTF-16 plus the PowerShell flags on Windows.
const MAX_COMMAND_BYTES: usize = 8_000;

fn writer_folder(hub: &Hub, id: i64) -> Result<PathBuf> {
    let job = hub.agent_job(id)?.context("Agent unavailable")?;
    ensure!(
        job.provider == Provider::Antigravity
            && job.can_write
            && job.permission_mode == Some(RoomPermissionMode::Auto)
            && hub.active_permission_mode(id) == job.permission_mode
            && !job
                .session
                .as_deref()
                .is_some_and(|s| s.starts_with("isolated:")),
        {
            hub.log_blocked_action(
                DenialSource::WritePolicy,
                "AntigravityCommand",
                id,
                job.room_id,
            );
            "Requires an active standard Antigravity Auto writer"
        }
    );
    Ok(job.folder)
}

fn scope(hub: &Hub, id: i64) -> Result<(CancellationToken, CancellationToken)> {
    let cancelled = crate::lock_or_recover(&hub.agent_runs, "agent_runs")
        .get(&id)
        .cloned()
        .context("Turn ended")?;
    let exited = crate::lock_or_recover(&hub.turn_exits, "turn_exits")
        .get(&id)
        .cloned()
        .context("Turn ended")?;
    Ok((cancelled, exited))
}

pub(super) async fn run(hub: &Hub, request: CommandReq) -> Result<String> {
    let id = hub.member(&request.member_key)?.id;
    let (cancelled, exited) = scope(hub, id).inspect_err(|_| {
        hub.log_provider_block(id, "AntigravityCommand", DenialSource::TurnEnded);
    })?;
    tokio::select! {
        biased;
        _ = cancelled.cancelled() => Err(anyhow!("Turn cancelled. Check the outcome before any further action.")),
        _ = exited.cancelled() => Err(anyhow!("Turn ended. Check the outcome before any further action.")),
        result = review_and_run(hub, id, &request.command) => result,
    }
}

async fn review_and_run(hub: &Hub, id: i64, script: &str) -> Result<String> {
    ensure!(
        !script.trim().is_empty()
            && script.len() <= MAX_COMMAND_BYTES
            && !script.chars().any(|c| {
                (c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
                    || matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
            })
            && !script.replace("\r\n", "\n").contains('\r'),
        {
            hub.log_provider_block(id, "AntigravityCommand", DenialSource::NotReviewable);
            anyhow!("Supply a reviewable shell command of at most {MAX_COMMAND_BYTES} bytes")
        }
    );
    let folder = writer_folder(hub, id)?;
    #[cfg(windows)]
    let (shell, shell_name) = (
        powershell_path().context("PowerShell 7 is required on PATH")?,
        "PowerShell",
    );
    #[cfg(target_os = "macos")]
    let (shell, shell_name) = (PathBuf::from("/bin/sh"), "/bin/sh");
    let summary = format!("{shell_name} in {}\n\n{script}", folder.display());
    ensure!(
        hub.ask_provider_approval(id, "AntigravityCommand", &summary, None)
            .await?,
        "Command declined or approval expired. Stop without retrying."
    );
    ensure!(
        writer_folder(hub, id)? == folder,
        "Turn, project or access changed"
    );
    #[cfg(windows)]
    let command = execute_powershell(&shell, &folder, script);
    #[cfg(target_os = "macos")]
    let command = execute_sh(&shell, &folder, script);
    tokio::time::timeout(COMMAND_TIMEOUT, command)
        .await
        .context("Command timed out. Check the outcome before any retry.")?
}

#[cfg(target_os = "macos")]
async fn execute_sh(
    shell: &std::path::Path,
    folder: &std::path::Path,
    script: &str,
) -> Result<String> {
    let mut command = crate::agents::command(shell);
    command
        .args(["-c", script])
        .current_dir(folder)
        .env_remove("GEMINI_API_KEY")
        .env_remove("ENV")
        .env_remove("BASH_ENV")
        .stdin(std::process::Stdio::null());
    crate::agents::proctree::capture_reviewed(&mut command).await
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Session {
        hub: Hub,
        directory: tempfile::TempDir,
        room: String,
        id: i64,
        key: String,
        cancel: CancellationToken,
    }

    impl Session {
        fn new() -> Self {
            let directory = tempfile::tempdir().unwrap();
            let hub = Hub::new(
                crate::db::open_in_memory().unwrap(),
                "http://127.0.0.1:7777",
            );
            let room = hub
                .create_room("", "Work", directory.path().to_str(), "review")
                .unwrap()
                .code;
            let id = hub
                .launch_agent(&room, Provider::Antigravity, "Coder", None, None)
                .unwrap();
            hub.conn()
                .execute("UPDATE rooms SET permission_mode='auto'", [])
                .unwrap();
            let key = hub
                .conn()
                .query_row("SELECT session_key FROM members WHERE id=?1", [id], |row| {
                    row.get(0)
                })
                .unwrap();
            let cancel = CancellationToken::new();
            hub.agent_runs.lock().unwrap().insert(id, cancel.clone());
            hub.turn_exits
                .lock()
                .unwrap()
                .insert(id, CancellationToken::new());
            Self {
                hub,
                directory,
                room,
                id,
                key,
                cancel,
            }
        }

        fn begin(&self) {
            self.hub
                .begin_task_turn(self.id, &self.hub.turn_start(self.id).unwrap())
                .unwrap();
        }

        fn request(&self, command: &str) -> CommandReq {
            CommandReq {
                member_key: self.key.clone(),
                command: command.into(),
            }
        }
    }

    #[tokio::test]
    async fn general_and_github_commands_use_the_same_approval() {
        #[cfg(windows)]
        if powershell_path().is_none() {
            eprintln!("PowerShell 7 unavailable");
            return;
        }
        let s = Session::new();
        s.begin();
        let marker = s.directory.path().join("result.txt");
        #[cfg(windows)]
        let cases = [
            ("Set-Content result.txt 'local command'", "local command"),
            (
                "function gh { Set-Content result.txt ($args -join ' ') }; gh issue create",
                "issue create",
            ),
            (
                "function gh { Set-Content result.txt ($args -join ' ') }; gh pr create",
                "pr create",
            ),
        ];
        #[cfg(target_os = "macos")]
        let cases = [
            (
                "printf '%s\\n' 'local command' > result.txt",
                "local command",
            ),
            (
                "gh() { printf '%s\\n' \"$*\" > result.txt; }; gh issue create",
                "issue create",
            ),
            (
                "gh() { printf '%s\\n' \"$*\" > result.txt; }; gh pr create",
                "pr create",
            ),
        ];
        for (script, expected) in cases {
            let approve = async {
                tokio::task::yield_now().await;
                assert!(!marker.exists(), "command ran before approval");
                let cards = s.hub.permission_requests(&s.room).unwrap();
                let card = cards.iter().find(|card| card.in_turn).unwrap();
                assert!(card.provider_approval);
                #[cfg(target_os = "macos")]
                assert!(card.command.starts_with("/bin/sh in "));
                assert!(card.command.ends_with(script));
                assert!(
                    card.command
                        .contains(&s.directory.path().display().to_string())
                );
                assert!(
                    s.hub
                        .decide_permission(card.id, "always", None, None)
                        .is_err()
                );
                s.hub
                    .decide_permission(card.id, "once", None, None)
                    .unwrap();
            };
            let (result, ()) = tokio::join!(run(&s.hub, s.request(script)), approve);
            assert!(result.unwrap().lines().next().unwrap().ends_with(": 0"));
            assert_eq!(std::fs::read_to_string(&marker).unwrap().trim(), expected);
            std::fs::remove_file(&marker).unwrap();
        }
        assert!(s.hub.turn_rules(s.id).unwrap().is_empty());
    }

    #[tokio::test]
    async fn denied_expired_and_cancelled_commands_do_not_run() {
        #[cfg(windows)]
        if powershell_path().is_none() {
            eprintln!("PowerShell 7 unavailable");
            return;
        }
        #[cfg(windows)]
        let script = "Set-Content result.txt unexpected";
        #[cfg(target_os = "macos")]
        let script = "printf unexpected > result.txt";
        for outcome in ["deny", "expire", "cancel"] {
            let s = Session::new();
            s.begin();
            let decide = async {
                tokio::task::yield_now().await;
                let cards = s.hub.permission_requests(&s.room).unwrap();
                let card = cards.iter().find(|card| card.in_turn).unwrap();
                match outcome {
                    "deny" => s
                        .hub
                        .decide_permission(card.id, "deny", None, None)
                        .unwrap(),
                    "expire" => s.hub.drop_prompt_waits(s.id),
                    _ => {
                        s.hub
                            .decide_permission(card.id, "once", None, None)
                            .unwrap();
                        s.cancel.cancel();
                    }
                }
            };
            let (result, ()) = tokio::join!(run(&s.hub, s.request(script)), decide);
            assert!(result.is_err());
            assert!(!s.directory.path().join("result.txt").exists());
        }
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn cancelling_a_running_command_stops_its_background_child() {
        let s = Session::new();
        s.begin();
        let started = s.directory.path().join("started");
        let result = s.directory.path().join("result.txt");
        let approve_and_cancel = async {
            tokio::task::yield_now().await;
            let cards = s.hub.permission_requests(&s.room).unwrap();
            let card = cards.iter().find(|card| card.in_turn).unwrap();
            s.hub
                .decide_permission(card.id, "once", None, None)
                .unwrap();
            tokio::time::timeout(Duration::from_secs(5), async {
                while !started.exists() {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            })
            .await
            .expect("background child did not start");
            s.cancel.cancel();
        };
        let script = "(touch started; sleep 1; touch result.txt) & wait";
        let (outcome, ()) = tokio::join!(run(&s.hub, s.request(script)), approve_and_cancel);
        assert!(outcome.unwrap_err().to_string().contains("Turn cancelled"));
        tokio::time::sleep(Duration::from_millis(1200)).await;
        assert!(!result.exists());
    }

    #[test]
    fn inactive_read_only_isolated_and_manual_turns_are_ineligible() {
        let s = Session::new();
        assert!(writer_folder(&s.hub, s.id).is_err());
        s.begin();
        assert!(writer_folder(&s.hub, s.id).is_ok());
        let other = s
            .hub
            .launch_agent(&s.room, Provider::Claude, "Reviewer", None, None)
            .unwrap();
        s.hub.set_writer(&s.room, Some(other)).unwrap();
        assert!(writer_folder(&s.hub, s.id).is_err());
        s.hub.set_writer(&s.room, Some(s.id)).unwrap();
        s.hub
            .conn()
            .execute("UPDATE members SET cli_session_id='isolated:test'", [])
            .unwrap();
        assert!(writer_folder(&s.hub, s.id).is_err());
        s.hub
            .conn()
            .execute_batch(
                "UPDATE members SET cli_session_id=NULL; UPDATE rooms SET permission_mode='manual';",
            )
            .unwrap();
        s.begin();
        assert!(writer_folder(&s.hub, s.id).is_err());
    }
}
