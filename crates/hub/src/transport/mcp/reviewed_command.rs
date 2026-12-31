use std::{path::PathBuf, sync::Arc, time::Duration};

use anyhow::{Context, Result, anyhow, ensure};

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
            && hub.active_permission_mode(id) == job.permission_mode,
        {
            hub.log_blocked_action(
                DenialSource::WritePolicy,
                "AntigravityCommand",
                id,
                job.room_id,
            );
            let refusal = "Requires an active standard Antigravity Auto writer";
            // Writing helps only the member that would run this as a writer.
            if job.provider == Provider::Antigravity
                && job.permission_mode == Some(RoomPermissionMode::Auto)
            {
                hub.write_refusal(id, refusal)
            } else {
                refusal.to_owned()
            }
        }
    );
    Ok(job.folder)
}

pub(super) async fn run(hub: &Arc<Hub>, request: CommandReq) -> Result<String> {
    let key = request.member_key.clone();
    let (id, cancelled, exited) = hub
        .run_blocking(move |h| {
            let id = h.member(&key)?.id;
            let (cancelled, exited) = h.turn_tokens(id).ok_or_else(|| {
                h.log_provider_block(id, "AntigravityCommand", DenialSource::TurnEnded);
                anyhow!("Turn ended")
            })?;
            Ok((id, cancelled, exited))
        })
        .await?;
    tokio::select! {
        biased;
        _ = cancelled.cancelled() => Err(anyhow!("Turn cancelled. Check the outcome before any further action.")),
        _ = exited.cancelled() => Err(anyhow!("Turn ended. Check the outcome before any further action.")),
        result = review_and_run(hub, id, &request.command) => result,
    }
}

async fn review_and_run(hub: &Arc<Hub>, id: i64, script: &str) -> Result<String> {
    if script.trim().is_empty()
        || script.len() > MAX_COMMAND_BYTES
        || script.chars().any(|c| {
            (c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
                || matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
        || script.replace("\r\n", "\n").contains('\r')
    {
        hub.run_blocking(move |h| {
            h.log_provider_block(id, "AntigravityCommand", DenialSource::NotReviewable);
            Ok(())
        })
        .await?;
        anyhow::bail!("Supply a reviewable shell command of at most {MAX_COMMAND_BYTES} bytes");
    }
    let folder = hub.run_blocking(move |h| writer_folder(h, id)).await?;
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
    let current_folder = hub.run_blocking(move |h| writer_folder(h, id)).await?;
    ensure!(current_folder == folder, "Turn, project or access changed");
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
    use tokio_util::sync::CancellationToken;

    struct Session {
        hub: Arc<Hub>,
        directory: tempfile::TempDir,
        room: String,
        id: i64,
        key: String,
        cancel: CancellationToken,
    }

    impl Session {
        fn new() -> Self {
            let directory = tempfile::tempdir().unwrap();
            let hub = Arc::new(Hub::new(crate::db::open_in_memory().unwrap()));
            let room = hub
                .create_room("", "Work", directory.path().to_str(), "review")
                .unwrap()
                .code;
            let id = hub
                .launch_test_agent(&room, Provider::Antigravity, &["Code"])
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
            // A chat turn the user started may write.
            let mut turn = self.hub.turn_start(self.id).unwrap();
            turn.woken_by_user = true;
            self.hub.begin_task_turn(self.id, &turn).unwrap();
        }

        fn request(&self, command: &str) -> CommandReq {
            CommandReq {
                member_key: self.key.clone(),
                command: command.into(),
            }
        }

        async fn wait_for_in_turn_card(&self) -> crate::permissions::PermissionRequestView {
            tokio::time::timeout(Duration::from_secs(5), async {
                loop {
                    let cards = self.hub.permission_requests(&self.room).unwrap();
                    if let Some(card) = cards.into_iter().find(|card| card.in_turn) {
                        return card;
                    }
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
            })
            .await
            .expect("in-turn approval card did not appear")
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
                let card = s.wait_for_in_turn_card().await;
                assert!(!marker.exists(), "command ran before approval");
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
                let card = s.wait_for_in_turn_card().await;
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
            let card = s.wait_for_in_turn_card().await;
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
    fn inactive_read_only_and_legacy_turns_are_ineligible() {
        let s = Session::new();
        assert!(writer_folder(&s.hub, s.id).is_err());
        s.begin();
        assert!(writer_folder(&s.hub, s.id).is_ok());
        let set_access = |access| {
            s.hub
                .active_turns
                .lock()
                .unwrap()
                .get_mut(&s.id)
                .unwrap()
                .access = Some(access);
        };
        set_access(crate::agents::TurnAccess::Read);
        assert!(writer_folder(&s.hub, s.id).is_err());
        set_access(crate::agents::TurnAccess::Write);
        assert!(writer_folder(&s.hub, s.id).is_ok());
        s.hub
            .conn()
            .execute("UPDATE rooms SET permission_mode=NULL", [])
            .unwrap();
        s.begin();
        assert!(writer_folder(&s.hub, s.id).is_err());
    }
}
