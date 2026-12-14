//! One reviewed GitHub operation. No shell, agent-supplied flags or saved CLI rules.
use std::{path::PathBuf, sync::Arc};

use anyhow::{Context, Result, ensure};
use rmcp::schemars;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::{agents::Provider, git, hub::Hub, permissions::RoomPermissionMode};

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct PullRequest {
    member_key: String,
    /// Project origin in owner/repository form.
    repo: String,
    head: String,
    base: String,
    title: String,
    body: String,
}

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
        "Requires an active standard Antigravity Auto writer"
    );
    Ok(job.folder)
}

impl PullRequest {
    fn review(&self) -> Result<String> {
        let segment = |s: &str| {
            !s.is_empty()
                && !s.starts_with(['-', '.'])
                && !s.contains("..")
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
        };
        ensure!(
            self.repo.split('/').count() == 2 && self.repo.split('/').all(segment),
            "Expected owner/repository"
        );
        ensure!(
            self.head != self.base
                && [&self.head, &self.base]
                    .iter()
                    .all(|s| s.split('/').all(segment)),
            "Expected distinct, simple branch names"
        );
        ensure!(
            !self.title.trim().is_empty()
                && !self.title.chars().any(char::is_control)
                && !self.body.contains('\0'),
            "Invalid PR text"
        );
        Ok(format!(
            "Create pull request on github.com/{}\n{} → {}\nTitle: {}\n\n{}",
            self.repo, self.head, self.base, self.title, self.body
        ))
    }

    async fn authorize(&self, hub: &Hub, id: i64) -> Result<Arc<()>> {
        let summary = self.review()?;
        let ticket = Arc::new(());
        {
            let mut turns = hub.active_turns.lock().expect("active turns");
            let turn = turns.get_mut(&id).context("Turn ended")?;
            ensure!(
                turn.pr_request.is_none(),
                "A PR was already requested this turn. Stop."
            );
            turn.pr_request = Some(ticket.clone());
        }
        ensure!(
            hub.ask_provider_approval(
                id,
                "CreatePullRequest",
                &summary,
                Some("Publish with the signed-in GitHub CLI account")
            )
            .await?,
            "PR approval denied or expired. Stop without retrying."
        );
        Ok(ticket)
    }

    pub(super) async fn submit(self, hub: &Hub) -> Result<String> {
        let id = hub.member(&self.member_key)?.id;
        let folder = writer_folder(hub, id)?;
        let git = git::find_program("git").context("Git unavailable")?;
        let gh = git::find_program("gh").context("GitHub CLI unavailable")?;
        ensure!(
            git.is_absolute() && gh.is_absolute(),
            "Absolute CLI paths required"
        );
        let ticket = self.authorize(hub, id).await?;
        ensure!(
            git::github_repo(&git, &folder).await.as_deref() == Some(&self.repo),
            "Project origin does not match the approved repository"
        );
        let endpoint = format!("repos/{}/pulls", self.repo);
        let (owner, _) = self
            .repo
            .split_once('/')
            .context("Missing repository owner")?;
        let query = format!(
            "{endpoint}?state=all&head={owner}:{}&base={}&per_page=1",
            self.head, self.base
        );
        let previous = git::run(&gh, &["api", "--hostname", "github.com", &query], &folder)
            .await
            .map_err(|_| anyhow::anyhow!("Cannot check existing pull requests. Stopped."))?;
        ensure!(
            serde_json::from_str::<Value>(&previous)? == json!([]),
            "A matching pull request already exists. Check open and closed PRs."
        );
        ensure!(
            writer_folder(hub, id)? == folder
                && hub
                    .active_turns
                    .lock()
                    .expect("active turns")
                    .get(&id)
                    .and_then(|turn| turn.pr_request.as_ref())
                    .is_some_and(|t| Arc::ptr_eq(t, &ticket)),
            "Turn or access changed"
        );
        let unknown = "PR outcome unverified. Check GitHub before any retry.";
        let result = git::run(
            &gh,
            &[
                "api",
                "--hostname",
                "github.com",
                "--method",
                "POST",
                &endpoint,
                "-f",
                &format!("head={}", self.head),
                "-f",
                &format!("base={}", self.base),
                "-f",
                &format!("title={}", self.title),
                "-f",
                &format!("body={}", self.body),
            ],
            &folder,
        )
        .await
        .map_err(|_| anyhow::anyhow!(unknown))?;
        let pr: Value = serde_json::from_str(&result).context(unknown)?;
        let number = pr["number"].as_u64().context(unknown)?;
        let url = format!("https://github.com/{}/pull/{number}", self.repo);
        ensure!(
            pr["html_url"] == url
                && pr["head"]["ref"] == self.head
                && pr["base"]["ref"] == self.base,
            "{unknown}"
        );
        Ok(url)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request() -> PullRequest {
        PullRequest {
            member_key: "private".into(),
            repo: "owner/project".into(),
            head: "fix/chat".into(),
            base: "main".into(),
            title: "Fix chat".into(),
            body: "Details\nSecond line".into(),
        }
    }

    #[test]
    fn review_excludes_member_key_and_rejects_ambiguous_destinations() {
        let mut pr = request();
        let summary = pr.review().unwrap();
        assert!(!summary.contains(&pr.member_key));
        assert!(summary.contains(&pr.body));
        pr.repo = "owner/project?redirect".into();
        assert!(pr.review().is_err());
        pr.repo = "owner/project".into();
        pr.head = "branch&base=other".into();
        assert!(pr.review().is_err());
    }

    #[tokio::test]
    async fn auto_approval_is_live_once_only_and_never_grants_gh() {
        for decision in ["deny", "once"] {
            let dir = tempfile::tempdir().unwrap();
            let hub = Hub::new(
                crate::db::open_in_memory().unwrap(),
                "http://127.0.0.1:7777",
            );
            let room = hub
                .create_room("", "Work", dir.path().to_str(), "review")
                .unwrap();
            let id = hub
                .launch_agent(&room.code, Provider::Antigravity, "Coder", None, None)
                .unwrap();
            hub.conn()
                .execute("UPDATE rooms SET permission_mode='auto'", [])
                .unwrap();
            assert!(writer_folder(&hub, id).is_err());
            hub.begin_task_turn(id, &hub.turn_start(id).unwrap())
                .unwrap();
            writer_folder(&hub, id).unwrap();
            let key: String = hub
                .conn()
                .query_row("SELECT session_key FROM members WHERE id=?1", [id], |row| {
                    row.get(0)
                })
                .unwrap();
            assert!(
                hub.request_permission(&key, "Bash", "gh pr create --title test", None)
                    .unwrap_err()
                    .to_string()
                    .contains("hub_create_pr")
            );
            let pr = request();
            let approve = async {
                tokio::task::yield_now().await;
                let cards = hub.permission_requests(&room.code).unwrap();
                assert_eq!(cards.len(), 1);
                let card = &cards[0];
                assert!(card.provider_approval && card.in_turn);
                assert_eq!(card.command, pr.review().unwrap());
                assert!(
                    hub.decide_permission(card.id, "always", None, None)
                        .is_err()
                );
                hub.decide_permission(card.id, decision, None, None)
                    .unwrap();
            };
            let (result, ()) = tokio::join!(pr.authorize(&hub, id), approve);
            assert_eq!(result.is_ok(), decision == "once");
            assert!(pr.authorize(&hub, id).await.is_err());
            assert!(hub.turn_rules(id).unwrap().is_empty());
            hub.conn()
                .execute(
                    "UPDATE members SET cli_session_id='isolated:test' WHERE id=?1",
                    [id],
                )
                .unwrap();
            assert!(writer_folder(&hub, id).is_err());
        }
    }
}
