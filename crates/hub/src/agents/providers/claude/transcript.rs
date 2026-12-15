use super::*;

/// The Claude Code version was created in a previous run (the transcript file is available on the drive).
pub(super) fn session_started_in(projects: Option<&Path>, job: &AgentJob) -> bool {
    match (projects, job.session.as_deref()) {
        (Some(dir), Some(id)) => claude_transcript_in(dir, id).is_some(),
        _ => false,
    }
}

/// Session transcript under `projects` (`<projects>/<directory>/<session>.jsonl`).
pub(super) fn claude_transcript_in(projects: &Path, session: &str) -> Option<PathBuf> {
    std::fs::read_dir(projects)
        .into_iter()
        .flatten()
        .flatten()
        .map(|d| d.path().join(format!("{session}.jsonl")))
        .find(|p| p.is_file())
}

/// The number of tokens of an Anthropic-type `usage` object: read-in (including cache) plus written-in.
pub(super) fn usage_tokens(u: &Value, with_cache_read: bool) -> Option<i64> {
    if !u.is_object() {
        return None;
    }
    let f = |k: &str| u[k].as_i64().unwrap_or(0);
    let read = if with_cache_read {
        f("cache_read_input_tokens")
    } else {
        0
    };
    let n = f("input_tokens") + f("cache_creation_input_tokens") + read + f("output_tokens");
    (n > 0).then_some(n)
}

/// Context size of the final model call in the Claude Code transcript: `usage` of the line
/// After Claude Code summarized the session himself, the number itself shrank.
pub(super) fn transcript_context_tokens(text: &str) -> Option<i64> {
    text.lines().rev().find_map(|line| {
        let line = line.trim();
        if !line.starts_with('{') || !line.contains("\"usage\"") {
            return None;
        }
        let v: Value = serde_json::from_str(line).ok()?;
        usage_tokens(&v["message"]["usage"], true)
    })
}

/// Read the end of the transcript (maximum 2 MB) to take context size.
pub(super) fn transcript_tail_tokens(path: &Path) -> Option<i64> {
    use std::io::{Read, Seek, SeekFrom};
    const TAIL: u64 = 2 * 1024 * 1024;
    let mut f = std::fs::File::open(path).ok()?;
    let len = f.metadata().ok()?.len();
    f.seek(SeekFrom::Start(len.saturating_sub(TAIL))).ok()?;
    let mut buf = Vec::new();
    f.read_to_end(&mut buf).ok()?;
    transcript_context_tokens(&String::from_utf8_lossy(&buf))
}

/// Sessions after a turn: taken from the transcript; otherwise, the new addition of the next turn
/// `usage` in the JSON result (excluding the cached reads).
pub(crate) fn session_size(job: &AgentJob, stdout: &[u8]) -> Option<SessionSize> {
    session_size_in(projects_dir(&job.folder).as_deref(), job, stdout)
}

pub(super) fn session_size_in(
    projects: Option<&Path>,
    job: &AgentJob,
    stdout: &[u8],
) -> Option<SessionSize> {
    if let Some(n) = projects
        .zip(job.session.as_deref())
        .and_then(|(dir, id)| claude_transcript_in(dir, id))
        .and_then(|p| transcript_tail_tokens(&p))
    {
        return Some(SessionSize::Exact(n));
    }
    let v = claude_result(stdout)?;
    usage_tokens(&v["usage"], false).map(SessionSize::Grew)
}
