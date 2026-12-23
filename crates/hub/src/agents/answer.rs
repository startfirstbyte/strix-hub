//! The runner of an answer run. It is not a turn: it shares no session, member status,
//! retry count, permission rule, or usage limit with one. See `hub/answer.rs`.

use super::diagnostics::TurnReport;
use super::{AgentEngine, Provider, proctree, providers, runner};
use crate::hub::Hub;
use crate::hub::answer::AnswerSlot;
use anyhow::{Context, Result, bail, ensure};
use std::path::PathBuf;
use std::sync::Arc;
use tokio_util::sync::CancellationToken;

/// What the runner needs for one answer run. It holds no member key.
pub(crate) struct AnswerJob {
    pub(crate) member_id: i64,
    pub(crate) room_id: i64,
    pub(crate) message_id: i64,
    pub(crate) label: String,
    pub(crate) provider: Provider,
    pub(crate) model: Option<String>,
    pub(crate) effort: Option<String>,
    pub(crate) folder: PathBuf,
    pub(crate) prompt: String,
    pub(crate) cancel: CancellationToken,
    pub(crate) _slot: AnswerSlot,
}

/// Start the processes of the admitted runs.
pub(super) fn start_queued(hub: &Arc<Hub>, eng: &AgentEngine) {
    for job in hub.take_answer_jobs() {
        tokio::spawn(run_answer(hub.clone(), eng.clone(), job));
    }
}

/// Run an admitted answer run to its end and save the result. Dropping the job frees its slot.
async fn run_answer(hub: Arc<Hub>, eng: AgentEngine, job: AnswerJob) {
    let reply = reply(&eng, &job).await;
    let (room, member) = (job.room_id, job.member_id);
    let saved = hub
        .run_blocking(move |h| match reply {
            Ok(reply) => h.commit_answer_run(&job, &reply),
            Err(error) => h.fail_answer_run(&job, &error.to_string()),
        })
        .await;
    if let Err(error) = saved {
        tracing::warn!(target: super::LOG_TARGET, room, member, %error, "Could not save the answer run");
    }
}

/// The final text of the provider process.
async fn reply(eng: &AgentEngine, job: &AnswerJob) -> Result<String> {
    ensure!(!job.cancel.is_cancelled(), "Cancelled");
    let mut cmd = providers::answer_command(job, eng)?;
    let (child, tree) = proctree::spawn(&mut cmd)
        .with_context(|| format!("Could not launch {}", job.provider.app()))?;
    let mut report = TurnReport::default();
    let process = report.spawned(&child);
    let done = tokio::select! {
        biased;
        _ = job.cancel.cancelled() => bail!("Cancelled"),
        done = proctree::wait_provider_lines(
            child,
            tree,
            providers::answer_input(job),
            tokio::time::sleep(eng.timeout),
            |_| {},
            process,
        ) => done?,
    };
    let out = done.output.context("The answer timed out")?;
    let (error, _session) =
        providers::parse_output(job.provider, out.status.success(), &out.stdout, &out.stderr);
    if let Some(error) = error {
        bail!("{}", runner::explain(&error));
    }
    providers::final_reply(job.provider, &out.stdout).context("The provider returned no reply")
}

#[cfg(test)]
mod live;
#[cfg(test)]
pub(crate) mod tests;
