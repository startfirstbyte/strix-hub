use std::{path::Path, process::Stdio, sync::Arc, time::Duration};

use anyhow::{Context, Result, bail, ensure};
use rmcp::schemars;
use serde::Deserialize;
use tokio::io::AsyncReadExt;

use crate::{agents::command, hub::Hub, projects::git};

const MAX_DIFF_BYTES: usize = 64 * 1024;
const MAX_NEW_FILE_LIST_BYTES: usize = 8 * 1024;
const DIFF_TIMEOUT: Duration = Duration::from_secs(20);

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub(super) struct Request {
    member_key: String,
    target: Target,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum Target {
    WorkingTree,
    Commit { sha: String },
    PullRequest { number: u64 },
}

pub(super) async fn run(hub: &Arc<Hub>, request: Request) -> Result<String> {
    let key = request.member_key.clone();
    let (member, cancel, folder) = hub
        .run_blocking(move |h| {
            let member = h.member(&key)?;
            ensure!(
                h.active_turn_access(member.id).is_some(),
                "Review diffs require an active labels-room turn"
            );
            let cancel = crate::lock_or_recover(&h.agent_runs, "agent_runs")
                .get(&member.id)
                .cloned()
                .context("Turn ended")?;
            let folder = h
                .room_project_folder(member.room_id)?
                .context("The room has no project folder")?;
            Ok((member, cancel, folder))
        })
        .await?;
    let diff = async {
        match request.target {
            Target::WorkingTree => git_diff(&folder, None).await,
            Target::Commit { sha } => git_diff(&folder, Some(&sha)).await,
            Target::PullRequest { number } => pr_diff(hub, member.room_id, &folder, number).await,
        }
    };
    let text = tokio::select! {
        biased;
        _ = cancel.cancelled() => bail!("Turn cancelled"),
        result = tokio::time::timeout(DIFF_TIMEOUT, diff) => result.context("Diff timed out")??,
    };
    hub.note_served(&request.member_key, &text);
    Ok(text)
}

const GIT_ARGS: [&str; 4] = [
    "--no-pager",
    "--no-optional-locks",
    "-c",
    "core.fsmonitor=false",
];

async fn git_diff(folder: &Path, commit: Option<&str>) -> Result<String> {
    let Some(sha) = commit else {
        return working_tree_diff(folder).await;
    };
    ensure!(
        (7..=64).contains(&sha.len()) && sha.bytes().all(|byte| byte.is_ascii_hexdigit()),
        "Supply a commit SHA of at least seven hexadecimal characters"
    );
    let show = [
        "show",
        "--no-ext-diff",
        "--no-textconv",
        "--no-show-signature",
        sha,
        "--",
    ];
    capture("git", folder, &[&GIT_ARGS[..], &show].concat(), None).await
}

/// The changes against `HEAD`, new files included. The names of new files and the tracked changes
/// come before the content of new files, so a large new file cannot push them out of a truncated
/// diff.
async fn working_tree_diff(folder: &Path) -> Result<String> {
    let diff = [
        "diff",
        "--no-ext-diff",
        "--no-textconv",
        "--stat=200",
        "--stat-graph-width=10",
        "--patch",
        "HEAD",
        "--",
    ];
    let tracked = capture("git", folder, &[&GIT_ARGS[..], &diff].concat(), None).await?;
    let text = match new_files(folder).await {
        Ok((names, patches)) => format!("{names}{tracked}{patches}"),
        Err(error) => {
            tracing::warn!(%error, "Could not list untracked files for a review diff");
            format!("{tracked}\n[New untracked files are not shown]")
        }
    };
    Ok(if text.len() > MAX_DIFF_BYTES {
        cut_to_limit(text.as_bytes())
    } else {
        text
    })
}

/// The names and the patches of the untracked files that Git does not ignore.
async fn new_files(folder: &Path) -> Result<(String, String)> {
    let scratch = tempfile::tempdir().context("Could not create a temporary folder")?;
    let index = scratch.path().join("index");
    add_untracked(folder, &index).await?;
    // Against the copied index, only the intent-to-add files count as added.
    let list = ["diff", "--no-ext-diff", "--diff-filter=A", "--name-only"];
    let names = capture(
        "git",
        folder,
        &[&GIT_ARGS[..], &list].concat(),
        Some(&index),
    )
    .await?;
    if names.is_empty() {
        return Ok((String::new(), String::new()));
    }
    let patch = [
        "diff",
        "--no-ext-diff",
        "--no-textconv",
        "--diff-filter=A",
        "--patch",
    ];
    let patches = capture(
        "git",
        folder,
        &[&GIT_ARGS[..], &patch].concat(),
        Some(&index),
    )
    .await?;
    Ok((new_file_list(&names), patches))
}

/// The head of a working-tree result: the new file names, cut at a line to leave room for changes.
fn new_file_list(names: &str) -> String {
    let mut list = String::from("New untracked files:\n");
    for name in names.lines() {
        if list.len() + name.len() > MAX_NEW_FILE_LIST_BYTES {
            list.push_str("[more new files are not listed]\n");
            break;
        }
        list.push_str(name);
        list.push('\n');
    }
    list.push('\n');
    list
}

/// The first [`MAX_DIFF_BYTES`] of a longer output, with a note that it was cut.
fn cut_to_limit(bytes: &[u8]) -> String {
    format!(
        "{}\n[Diff truncated after 64 KiB]",
        String::from_utf8_lossy(&bytes[..MAX_DIFF_BYTES])
    )
}

/// Copy the Git index to `index` and mark the untracked files in the copy as intent-to-add, so
/// that a diff shows them. The project's index stays as it is.
async fn add_untracked(folder: &Path, index: &Path) -> Result<()> {
    let locate = ["rev-parse", "--git-path", "index"];
    let real = capture("git", folder, &[&GIT_ARGS[..], &locate].concat(), None).await?;
    let real = folder.join(real.trim_end_matches(['\r', '\n']));
    if real.is_file() {
        // Git trusts the file times in an index only as far as the index's own time.
        let modified = std::fs::metadata(&real)?.modified()?;
        std::fs::copy(&real, index)?;
        std::fs::File::options()
            .write(true)
            .open(index)?
            .set_modified(modified)?;
    }
    let add = ["add", "--intent-to-add", "--", ":/"];
    capture("git", folder, &[&GIT_ARGS[..], &add].concat(), Some(index)).await?;
    Ok(())
}

async fn pr_diff(hub: &Arc<Hub>, room: i64, folder: &Path, number: u64) -> Result<String> {
    let number = i64::try_from(number).context("PR number is too large")?;
    ensure!(number > 0, "Supply a positive PR number");
    let (linked, room_repo) = hub
        .run_blocking(move |h| {
            let prs = h.room_prs(room)?;
            let mut repos = prs
                .iter()
                .filter(|pr| pr.number == number)
                .map(|pr| pr.repo.clone());
            let linked = repos.next();
            ensure!(
                repos.next().is_none(),
                "This room tracks that PR number in multiple repositories"
            );
            let (room_repo, _) = h.room_repo(room)?;
            Ok((linked, room_repo))
        })
        .await?;
    let origin = match (linked.as_ref(), room_repo.as_ref()) {
        (None, None) => match git::find_program("git") {
            Some(git) => git::github_repo(&git, folder).await,
            None => None,
        },
        _ => None,
    };
    let repo = linked
        .as_ref()
        .or(room_repo.as_ref())
        .or(origin.as_ref())
        .context("The GitHub repository is unknown. Link the PR to this room first")?;
    let valid_part = |part: &str| {
        !part.is_empty()
            && part
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"_.-".contains(&byte))
    };
    ensure!(
        repo.split_once('/')
            .is_some_and(|(owner, name)| valid_part(owner) && valid_part(name)),
        "Invalid GitHub repository"
    );
    capture(
        "gh",
        folder,
        &[
            "pr",
            "diff",
            &number.to_string(),
            "--color",
            "never",
            "--repo",
            &format!("github.com/{repo}"),
        ],
        None,
    )
    .await
}

/// Run `program` in `folder` and return its output. `index` replaces the Git index.
async fn capture(
    program: &str,
    folder: &Path,
    args: &[&str],
    index: Option<&Path>,
) -> Result<String> {
    let binary =
        git::find_program(program).with_context(|| format!("Could not find {program} on PATH"))?;
    let mut command = command(&binary);
    command
        .args(args)
        .current_dir(folder)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .env("GH_PROMPT_DISABLED", "1")
        .env("GH_PAGER", "")
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(Stdio::null())
        .stderr(Stdio::null());
    if let Some(index) = index {
        command.env("GIT_INDEX_FILE", index);
    }
    let mut child = command
        .spawn()
        .with_context(|| format!("Could not start {program}"))?;
    let mut bytes = Vec::new();
    child
        .stdout
        .take()
        .context("Missing diff output")?
        .take(MAX_DIFF_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .await?;
    if bytes.len() > MAX_DIFF_BYTES {
        return Ok(cut_to_limit(&bytes));
    }
    ensure!(
        child.wait().await?.success(),
        "{program} could not read the diff. Check the revision, project, and CLI access"
    );
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn reads_commit_and_working_tree_diffs_in_the_project() {
        let project = tempfile::tempdir().unwrap();
        let folder = project.path();
        let git = git::find_program("git").unwrap();
        let run = |args: &[&str]| {
            let output = std::process::Command::new(&git)
                .args(args)
                .current_dir(folder)
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
            String::from_utf8(output.stdout).unwrap()
        };
        run(&["init", "-q"]);
        let file = folder.join("note.txt");
        std::fs::write(&file, "first version\n").unwrap();
        run(&["add", "note.txt"]);
        run(&[
            "-c",
            "user.email=fixture@example.test",
            "-c",
            "user.name=Fixture",
            "-c",
            "commit.gpgsign=false",
            "-c",
            "core.hooksPath=.disabled-hooks",
            "commit",
            "-qm",
            "Initial",
        ]);
        let sha = run(&["rev-parse", "HEAD"]);
        std::fs::write(&file, "second version\n").unwrap();
        std::fs::write(folder.join(".gitignore"), "secret.txt\n").unwrap();
        std::fs::write(folder.join("secret.txt"), "ignored content\n").unwrap();
        std::fs::write(folder.join("added.txt"), "brand new file\n").unwrap();

        let hub = Arc::new(Hub::new(crate::db::open_in_memory().unwrap()));
        let providers =
            ["codex", "claude", "antigravity"].map(|provider| crate::hub::NewRoomProvider {
                provider: provider.into(),
                master: provider == "codex",
                label_ids: vec![],
                model: None,
                effort: None,
            });
        let room = hub
            .create_labels_room(folder.to_str().unwrap(), &providers)
            .unwrap();
        for member in hub.members(&room.code).unwrap() {
            let _activity = hub.begin_activity(member.id);
            let key = hub.agent_job(member.id).unwrap().unwrap().key;
            let request = |target| Request {
                member_key: key.clone(),
                target,
            };
            assert!(
                super::run(&hub, request(Target::WorkingTree))
                    .await
                    .is_err()
            );
            let turn = hub.turn_start(member.id).unwrap();
            hub.begin_task_turn(member.id, &turn).unwrap();
            hub.agent_runs
                .lock()
                .unwrap()
                .insert(member.id, tokio_util::sync::CancellationToken::new());
            let commit = super::run(
                &hub,
                request(Target::Commit {
                    sha: sha.trim().into(),
                }),
            )
            .await
            .unwrap();
            assert!(commit.contains("+first version"));
            let working_tree = super::run(&hub, request(Target::WorkingTree))
                .await
                .unwrap();
            assert!(working_tree.contains("-first version\n+second version"));
            assert!(working_tree.contains("+brand new file"), "{working_tree}");
            assert!(!working_tree.contains("ignored content"));
            let expected = if member.app == "antigravity" {
                use crate::text::estimate_tokens;
                (estimate_tokens(&commit) + estimate_tokens(&working_tree)) as i64
            } else {
                0
            };
            assert_eq!(hub.turn_measure(member.id), Some((expected, 0)));
        }
        // The review diff works on a copy of the index.
        assert!(run(&["status", "--porcelain"]).contains("?? added.txt"));
        assert!(git_diff(folder, Some("--help")).await.is_err());
        assert_eq!(std::fs::read_to_string(file).unwrap(), "second version\n");
    }

    #[tokio::test]
    async fn reads_the_working_tree_of_a_worktree_room() {
        let project = tempfile::tempdir().unwrap();
        let work = tempfile::tempdir().unwrap();
        let git = git::find_program("git").unwrap();
        for folder in [project.path(), work.path()] {
            let run = |args: &[&str]| {
                let status = std::process::Command::new(&git)
                    .args(args)
                    .current_dir(folder)
                    .status()
                    .unwrap();
                assert!(status.success(), "git {args:?}");
            };
            run(&["init", "-q"]);
            run(&[
                "-c",
                "user.email=fixture@example.test",
                "-c",
                "user.name=Fixture",
                "-c",
                "commit.gpgsign=false",
                "-c",
                "core.hooksPath=.disabled-hooks",
                "commit",
                "-qm",
                "Initial",
                "--allow-empty",
            ]);
        }
        std::fs::write(project.path().join("project.txt"), "project change\n").unwrap();
        std::fs::write(work.path().join("work.txt"), "work change\n").unwrap();

        let hub = Arc::new(Hub::new(crate::db::open_in_memory().unwrap()));
        let providers = [crate::hub::NewRoomProvider {
            provider: "claude".into(),
            master: true,
            label_ids: vec![],
            model: None,
            effort: None,
        }];
        let room = hub
            .create_labels_room(project.path().to_str().unwrap(), &providers)
            .unwrap();
        hub.conn()
            .execute(
                "UPDATE rooms SET folder = ?2 WHERE code = ?1",
                rusqlite::params![room.code, work.path().to_str().unwrap()],
            )
            .unwrap();
        let member = hub.members(&room.code).unwrap().remove(0);
        let _activity = hub.begin_activity(member.id);
        let turn = hub.turn_start(member.id).unwrap();
        hub.begin_task_turn(member.id, &turn).unwrap();
        hub.agent_runs
            .lock()
            .unwrap()
            .insert(member.id, tokio_util::sync::CancellationToken::new());
        let request = Request {
            member_key: hub.agent_job(member.id).unwrap().unwrap().key,
            target: Target::WorkingTree,
        };

        let diff = super::run(&hub, request).await.unwrap();

        assert!(diff.contains("+work change"), "{diff}");
        assert!(!diff.contains("project change"), "{diff}");
    }

    #[tokio::test]
    async fn new_files_do_not_hide_tracked_changes() {
        let project = tempfile::tempdir().unwrap();
        let folder = project.path();
        let git = git::find_program("git").unwrap();
        let run = |args: &[&str]| {
            let status = std::process::Command::new(&git)
                .args(args)
                .current_dir(folder)
                .status()
                .unwrap();
            assert!(status.success(), "git {args:?}");
        };
        run(&["init", "-q"]);
        std::fs::create_dir(folder.join("src")).unwrap();
        std::fs::create_dir(folder.join("build")).unwrap();
        std::fs::write(folder.join("src/code.txt"), "old code\n").unwrap();
        run(&["add", "src"]);
        run(&[
            "-c",
            "user.email=fixture@example.test",
            "-c",
            "user.name=Fixture",
            "-c",
            "commit.gpgsign=false",
            "-c",
            "core.hooksPath=.disabled-hooks",
            "commit",
            "-qm",
            "Initial",
        ]);
        std::fs::write(folder.join("src/code.txt"), "changed code\n").unwrap();
        // Both sort before `src`: one patch and one file list that are each over the limit.
        std::fs::write(folder.join("big.log"), "noise\n".repeat(20_000)).unwrap();
        for n in 0..400 {
            let name = format!("build/{}-{n}.txt", "generated-output".repeat(4));
            std::fs::write(folder.join(name), "noise\n").unwrap();
        }

        let diff = git_diff(folder, None).await.unwrap();

        assert!(diff.contains("+changed code"), "{diff}");
        assert!(diff.contains("big.log"));
        assert!(diff.contains("more new files are not listed"));
        assert!(diff.ends_with("[Diff truncated after 64 KiB]"));
    }

    #[tokio::test]
    async fn general_room_rejects_review_diff_during_active_turn() {
        let root = tempfile::tempdir().unwrap();
        let hub = Arc::new(Hub::with_test_general_root(root.path()));
        let room = hub.create_test_general_room();
        let id = hub.members(&room.code).unwrap()[0].id;
        let _activity = hub.begin_activity(id);
        let turn = hub.turn_start(id).unwrap();
        hub.begin_task_turn(id, &turn).unwrap();
        hub.agent_runs
            .lock()
            .unwrap()
            .insert(id, tokio_util::sync::CancellationToken::new());
        let request = Request {
            member_key: hub.agent_job(id).unwrap().unwrap().key,
            target: Target::WorkingTree,
        };
        assert_eq!(
            run(&hub, request).await.unwrap_err().to_string(),
            "The room has no project folder"
        );
    }
}
