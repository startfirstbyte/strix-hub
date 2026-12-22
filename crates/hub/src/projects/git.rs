//! Read the repository and pull request state using the local `git` and `gh` commands.
//!
//! Pure functions parse output for testing. CLI commands have timeouts
//! and run without opening a console window on Windows.

use std::{
    path::{Path, PathBuf},
    time::Duration,
};

use anyhow::{Context, Result, bail};
use serde::Serialize;
use serde_json::Value;

/// The Git working tree that work in `folder` changes: the closest folder with a `.git` entry, or
/// `folder` itself outside Git. `None` for an empty path.
pub(crate) fn working_tree(folder: &Path) -> Option<PathBuf> {
    if folder.as_os_str().is_empty() {
        return None;
    }
    // A missing folder still compares by its stored path.
    let folder = std::fs::canonicalize(folder).unwrap_or_else(|_| folder.to_path_buf());
    let root = folder
        .ancestors()
        .find(|dir| dir.join(".git").exists())
        .unwrap_or(&folder);
    Some(root.to_path_buf())
}

/// A git or g command that runs too far, it's off.
const COMMAND_TIMEOUT: Duration = Duration::from_secs(20);

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct GitStatus {
    pub(crate) branch: Option<String>,
    pub(crate) upstream: Option<String>,
    pub(crate) ahead: i64,
    pub(crate) behind: i64,
    /// The number of files being repaired, staged or not yet tracked.
    pub(crate) dirty: i64,
}

/// The `git status --porcelain=v2 --branch` is analyzed.
pub(crate) fn parse_status(out: &str) -> GitStatus {
    let mut s = GitStatus::default();
    for line in out.lines() {
        if let Some(rest) = line.strip_prefix("# branch.head ") {
            if rest != "(detached)" {
                s.branch = Some(rest.to_string());
            }
        } else if let Some(rest) = line.strip_prefix("# branch.upstream ") {
            s.upstream = Some(rest.to_string());
        } else if let Some(rest) = line.strip_prefix("# branch.ab ") {
            for part in rest.split_whitespace() {
                if let Some(n) = part.strip_prefix('+') {
                    s.ahead = n.parse().unwrap_or(0);
                } else if let Some(n) = part.strip_prefix('-') {
                    s.behind = n.parse().unwrap_or(0);
                }
            }
        } else if !line.starts_with('#') && !line.is_empty() && !line.starts_with('!') {
            s.dirty += 1;
        }
    }
    s
}

/// `owner/name` from GitHub remote URL (https or ssh). Other hosts return `None`.
pub(crate) fn parse_repo(url: &str) -> Option<String> {
    let url = url.trim();
    let rest = url
        .strip_prefix("https://github.com/")
        .or_else(|| url.strip_prefix("http://github.com/"))
        .or_else(|| url.strip_prefix("git@github.com:"))
        .or_else(|| url.strip_prefix("ssh://git@github.com/"))?;
    let rest = rest.trim_end_matches('/').trim_end_matches(".git");
    let mut parts = rest.split('/');
    let (owner, name) = (parts.next()?, parts.next()?);
    if owner.is_empty() || name.is_empty() || parts.next().is_some() {
        return None;
    }
    Some(format!("{owner}/{name}"))
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct PrState {
    pub number: i64,
    pub title: String,
    pub url: String,
    /// open, draft, merged, closed
    pub state: String,
    /// pass, fail, pending, none
    pub checks: String,
    /// The name of the check, the error, the spacing.
    pub failing: String,
    /// approved, changes_requested, review_required, or empty
    pub review: String,
    pub conflict: bool,
    pub additions: i64,
    pub deletions: i64,
    pub comments: i64,
}

/// The `gh pr ... --json` schools need to be read.
pub(crate) const PR_FIELDS: &str = "number,title,url,state,isDraft,reviewDecision,statusCheckRollup,mergeable,additions,deletions,comments";

/// Analyze a PR from `gh`'s JSON.
pub(crate) fn parse_pr(v: &Value) -> PrState {
    let state = match v["state"].as_str().unwrap_or("") {
        "MERGED" => "merged",
        "CLOSED" => "closed",
        _ if v["isDraft"].as_bool() == Some(true) => "draft",
        _ => "open",
    };
    let mut failing = vec![];
    let mut pending = false;
    let mut any = false;
    for c in v["statusCheckRollup"].as_array().into_iter().flatten() {
        any = true;
        let name = c["name"]
            .as_str()
            .or_else(|| c["context"].as_str())
            .unwrap_or("check");
        // CheckRun has a status/conclusion; StatusContext has a state.
        let verdict = match (
            c["status"].as_str(),
            c["conclusion"].as_str(),
            c["state"].as_str(),
        ) {
            (_, _, Some("FAILURE" | "ERROR")) => "fail",
            (_, _, Some("PENDING" | "EXPECTED")) => "pending",
            (_, _, Some(_)) => "pass",
            (Some(s), _, _) if s != "COMPLETED" => "pending",
            (
                _,
                Some("FAILURE" | "TIMED_OUT" | "CANCELLED" | "ACTION_REQUIRED" | "STARTUP_FAILURE"),
                _,
            ) => "fail",
            _ => "pass",
        };
        match verdict {
            "fail" => failing.push(name.to_string()),
            "pending" => pending = true,
            _ => {}
        }
    }
    let checks = if !failing.is_empty() {
        "fail"
    } else if pending {
        "pending"
    } else if any {
        "pass"
    } else {
        "none"
    };
    let review = match v["reviewDecision"].as_str().unwrap_or("") {
        "APPROVED" => "approved",
        "CHANGES_REQUESTED" => "changes_requested",
        "REVIEW_REQUIRED" => "review_required",
        _ => "",
    };
    let comments = match &v["comments"] {
        Value::Array(a) => a.len() as i64,
        Value::Object(o) => o.get("totalCount").and_then(Value::as_i64).unwrap_or(0),
        other => other.as_i64().unwrap_or(0),
    };
    PrState {
        number: v["number"].as_i64().unwrap_or(0),
        title: v["title"].as_str().unwrap_or("").to_string(),
        url: v["url"].as_str().unwrap_or("").to_string(),
        state: state.into(),
        checks: checks.into(),
        failing: failing.join(", "),
        review: review.into(),
        conflict: v["mergeable"].as_str() == Some("CONFLICTING"),
        additions: v["additions"].as_i64().unwrap_or(0),
        deletions: v["deletions"].as_i64().unwrap_or(0),
        comments,
    }
}

/// The short story line when PR changes status. `None` = nothing to report.
pub(crate) fn pr_change(old: Option<&PrState>, new: &PrState) -> Option<String> {
    let n = new.number;
    let Some(old) = old else {
        return Some(format!("Tracking PR #{n} \"{}\".", new.title));
    };
    if old.state != new.state {
        match new.state.as_str() {
            "merged" => return Some(format!("PR #{n} was merged.")),
            "closed" => return Some(format!("PR #{n} was closed.")),
            "open" if old.state == "draft" => {
                return Some(format!("PR #{n} is ready for review."));
            }
            _ => {}
        }
    }
    let mut parts = vec![];
    if old.checks != new.checks {
        match new.checks.as_str() {
            "fail" => parts.push(format!("CI failed ({})", new.failing)),
            "pass" if old.checks != "none" => parts.push("CI qua".to_string()),
            _ => {}
        }
    } else if new.checks == "fail" && old.failing != new.failing {
        parts.push(format!("CI failed ({})", new.failing));
    }
    if old.review != new.review {
        match new.review.as_str() {
            "approved" => parts.push("approved".to_string()),
            "changes_requested" => parts.push("changes requested".to_string()),
            _ => {}
        }
    }
    if new.conflict && !old.conflict {
        parts.push("conflicts with the base branch".to_string());
    }
    if parts.is_empty() {
        None
    } else {
        Some(format!("PR #{n}: {}.", parts.join(", ")))
    }
}

/// Find a command on PATH (plus `.exe` on Windows).
pub fn find_program(name: &str) -> Option<PathBuf> {
    let exe = if cfg!(windows) {
        format!("{name}.exe")
    } else {
        name.to_string()
    };
    std::env::var_os("PATH")
        .map(|p| std::env::split_paths(&p).collect::<Vec<_>>())
        .unwrap_or_default()
        .into_iter()
        .map(|d| d.join(&exe))
        .find(|p| p.is_file())
}

/// Run a command in `dir`, return the stdout.
pub(crate) async fn run(program: &Path, args: &[&str], dir: &Path) -> Result<String> {
    let mut cmd = tokio::process::Command::new(program);
    cmd.args(args)
        .current_dir(dir)
        .env("GH_PROMPT_DISABLED", "1")
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(std::process::Stdio::null())
        .kill_on_drop(true);
    #[cfg(windows)]
    cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    let out = tokio::time::timeout(COMMAND_TIMEOUT, cmd.output())
        .await
        .map_err(|_| {
            anyhow::anyhow!(
                "{} timed out after {} seconds",
                program.display(),
                COMMAND_TIMEOUT.as_secs()
            )
        })?
        .with_context(|| format!("Could not run {}", program.display()))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        bail!("{} {}: {}", program.display(), args.join(" "), err.trim());
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Git status of the folder. `None` if the folder is not a repo git.
pub(crate) async fn status(git: &Path, dir: &Path) -> Option<GitStatus> {
    run(
        git,
        &[
            "--no-optional-locks",
            "status",
            "--porcelain=v2",
            "--branch",
        ],
        dir,
    )
    .await
    .ok()
    .map(|o| parse_status(&o))
}

/// `owner/name` of remote origin if it's on GitHub.
pub(crate) async fn github_repo(git: &Path, dir: &Path) -> Option<String> {
    run(git, &["remote", "get-url", "origin"], dir)
        .await
        .ok()
        .and_then(|u| parse_repo(&u))
}

/// The open PR from `branch` (newest previous), including merged or closed.
pub(crate) async fn prs_for_branch(
    gh: &Path,
    dir: &Path,
    repo: &str,
    branch: &str,
) -> Result<Vec<PrState>> {
    let out = run(
        gh,
        &[
            "pr", "list", "--repo", repo, "--head", branch, "--state", "all", "--limit", "3",
            "--json", PR_FIELDS,
        ],
        dir,
    )
    .await?;
    let v: Value = serde_json::from_str(&out).context("Could not parse gh pr list output")?;
    Ok(v.as_array().into_iter().flatten().map(parse_pr).collect())
}

/// A PR by the numbers.
pub(crate) async fn pr(gh: &Path, dir: &Path, repo: &str, number: i64) -> Result<PrState> {
    let n = number.to_string();
    let out = run(
        gh,
        &["pr", "view", &n, "--repo", repo, "--json", PR_FIELDS],
        dir,
    )
    .await?;
    let v: Value = serde_json::from_str(&out).context("Could not parse gh pr view output")?;
    Ok(parse_pr(&v))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_porcelain_v2() {
        let out = "# branch.oid abc\n# branch.head feat/payment\n# branch.upstream origin/feat/payment\n# branch.ab +2 -1\n1 .M N... 100644 100644 100644 a b src/a.rs\n? new.txt\n! ignored.log\n";
        let s = parse_status(out);
        assert_eq!(s.branch.as_deref(), Some("feat/payment"));
        assert_eq!(s.upstream.as_deref(), Some("origin/feat/payment"));
        assert_eq!((s.ahead, s.behind, s.dirty), (2, 1, 2));
        let d = parse_status("# branch.oid abc\n# branch.head (detached)\n");
        assert_eq!(d.branch, None);
    }

    #[test]
    fn parses_github_remotes() {
        assert_eq!(
            parse_repo("https://github.com/a/b.git\n").as_deref(),
            Some("a/b")
        );
        assert_eq!(parse_repo("git@github.com:a/b.git").as_deref(), Some("a/b"));
        assert_eq!(
            parse_repo("ssh://git@github.com/a/b").as_deref(),
            Some("a/b")
        );
        assert_eq!(parse_repo("https://gitlab.com/a/b.git"), None);
        assert_eq!(parse_repo("https://github.com/a"), None);
    }

    #[test]
    fn parses_pr_checks_and_review() {
        let v = json!({
            "number": 12, "title": "Split payments", "url": "u", "state": "OPEN", "isDraft": false,
            "reviewDecision": "REVIEW_REQUIRED", "mergeable": "MERGEABLE",
            "additions": 842, "deletions": 120, "comments": [{}, {}, {}],
            "statusCheckRollup": [
                {"__typename": "CheckRun", "name": "build", "status": "COMPLETED", "conclusion": "SUCCESS"},
                {"__typename": "CheckRun", "name": "test_refund", "status": "COMPLETED", "conclusion": "FAILURE"},
                {"__typename": "StatusContext", "context": "lint", "state": "PENDING"}
            ]
        });
        let p = parse_pr(&v);
        assert_eq!(p.state, "open");
        assert_eq!(p.checks, "fail");
        assert_eq!(p.failing, "test_refund");
        assert_eq!(p.review, "review_required");
        assert_eq!((p.additions, p.deletions, p.comments), (842, 120, 3));
        let d = parse_pr(
            &json!({"number": 1, "state": "OPEN", "isDraft": true, "statusCheckRollup": []}),
        );
        assert_eq!((d.state.as_str(), d.checks.as_str()), ("draft", "none"));
        let m = parse_pr(&json!({"number": 2, "state": "MERGED", "mergeable": "CONFLICTING"}));
        assert_eq!(m.state, "merged");
        assert!(m.conflict);
    }

    #[test]
    fn reports_only_meaningful_changes() {
        let base = PrState {
            number: 12,
            state: "open".into(),
            checks: "pending".into(),
            ..Default::default()
        };
        let mut fail = base.clone();
        fail.checks = "fail".into();
        fail.failing = "test_refund".into();
        assert_eq!(
            pr_change(Some(&base), &fail).unwrap(),
            "PR #12: CI failed (test_refund)."
        );
        let mut pass = base.clone();
        pass.checks = "pass".into();
        assert_eq!(pr_change(Some(&fail), &pass).unwrap(), "PR #12: CI qua.");
        assert_eq!(pr_change(Some(&base), &base), None);
        let mut pending_more = base.clone();
        pending_more.additions = 10;
        assert_eq!(pr_change(Some(&base), &pending_more), None);
        let mut merged = base.clone();
        merged.state = "merged".into();
        assert_eq!(
            pr_change(Some(&base), &merged).unwrap(),
            "PR #12 was merged."
        );
        let mut approved = pass.clone();
        approved.review = "approved".into();
        assert_eq!(
            pr_change(Some(&pass), &approved).unwrap(),
            "PR #12: approved."
        );
        assert!(
            pr_change(None, &base)
                .unwrap()
                .starts_with("Tracking PR #12")
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn status_passes_no_optional_locks_before_status() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("args.txt");
        let fake_git = dir.path().join("fake-git.sh");
        std::fs::write(
            &fake_git,
            format!(
                "#!/bin/sh\nprintf '%s\\n' \"$*\" > \"{}\"\nprintf '# branch.head main\\n'\n",
                log.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&fake_git, std::fs::Permissions::from_mode(0o755)).unwrap();

        let result = status(&fake_git, dir.path()).await.unwrap();
        assert_eq!(result.branch.as_deref(), Some("main"));
        let args = std::fs::read_to_string(&log).unwrap();
        assert_eq!(
            args.trim(),
            "--no-optional-locks status --porcelain=v2 --branch"
        );
    }
}
