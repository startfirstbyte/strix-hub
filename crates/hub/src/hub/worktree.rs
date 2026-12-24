//! A room that works in a Git worktree of its own.
//!
//! The worktree is `<parent>/<repo>.worktrees/<code>` on the branch `strix/room-<code>`, started
//! from the project folder's `HEAD`. A creation that fails removes only what it made itself.

use std::{
    path::{Path, PathBuf},
    process::Stdio,
    sync::Arc,
    time::Duration,
};

use anyhow::{Context, Result, anyhow, bail};
use rusqlite::{OptionalExtension, params};

use super::{
    Hub, NewRoomProvider, RoomInfo, labels, projects::normalize_folder, random_code,
    rooms::upsert_project,
};

/// The app gives up on a Hub call after 60 seconds, so the checkout must end before that.
const ADD_LIMIT: Duration = Duration::from_secs(45);
/// A Git question or removal that takes longer than this is stuck.
const GIT_LIMIT: Duration = Duration::from_secs(20);
/// Git exports these to its hooks. An inherited value would aim a command at another repository.
const GIT_LOCATION_ENV: [&str; 4] = [
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_INDEX_FILE",
    "GIT_COMMON_DIR",
];
const CODE_ATTEMPTS: usize = 20;

/// Where a project folder sits in its repository, read before the worktree is made.
struct Source {
    git: PathBuf,
    /// The root of the working tree that holds the project folder.
    root: PathBuf,
    /// The project folder inside `root`; empty at the root.
    prefix: String,
    /// The commit the branch starts from.
    start: String,
}

impl Source {
    async fn read(folder: &Path) -> Result<Self> {
        if !folder.is_dir() {
            bail!("Project folder {} does not exist", folder.display());
        }
        let git = crate::git::find_program("git").context("A worktree needs Git")?;
        let ask = |args: &'static [&'static str]| run_git(&git, folder, args, GIT_LIMIT);
        let root = ask(&["rev-parse", "--show-toplevel"])
            .await
            .map_err(|_| anyhow!("A worktree needs a Git repository"))?;
        let prefix = ask(&["rev-parse", "--show-prefix"]).await?;
        let start = ask(&["rev-parse", "--verify", "--quiet", "HEAD"])
            .await
            .map_err(|_| anyhow!("Commit once before creating a worktree"))?;
        let source = Self {
            // Git prints forward slashes; stored paths compare as strings.
            root: Path::new(root.trim()).components().collect(),
            prefix: prefix.trim().trim_end_matches('/').to_string(),
            start: start.trim().to_string(),
            git,
        };
        if !source.prefix.is_empty() {
            let object = format!("{}:{}", source.start, source.prefix);
            let kind = source.git(&["cat-file", "-t", &object]).await;
            if !kind.is_ok_and(|kind| kind.trim() == "tree") {
                bail!("This folder is not in the last commit");
            }
        }
        Ok(source)
    }

    async fn git(&self, args: &[&str]) -> Result<String> {
        run_git(&self.git, &self.root, args, GIT_LIMIT).await
    }

    /// The directory beside the repository that holds its room worktrees.
    fn worktrees(&self) -> Result<PathBuf> {
        let (Some(parent), Some(name)) = (self.root.parent(), self.root.file_name()) else {
            bail!("A worktree needs a folder beside the repository");
        };
        let mut name = name.to_os_string();
        name.push(".worktrees");
        Ok(parent.join(name))
    }
}

/// The worktree that one creation makes.
struct Planned {
    code: String,
    path: PathBuf,
    /// `<repo>.worktrees` was not there before, so a failure removes it again.
    new_parent: bool,
}

impl Planned {
    fn branch(&self) -> String {
        format!("strix/room-{}", self.code)
    }
}

/// Run Git in `dir`. At `limit` the whole process tree, hooks included, is killed.
async fn run_git(git: &Path, dir: &Path, args: &[&str], limit: Duration) -> Result<String> {
    let mut cmd = tokio::process::Command::new(git);
    cmd.args(args)
        .current_dir(dir)
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    for name in GIT_LOCATION_ENV {
        cmd.env_remove(name);
    }
    #[cfg(windows)]
    cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    let (child, tree) = crate::proctree::spawn(&mut cmd).context("Could not run Git")?;
    let done = crate::proctree::wait(child, tree, Vec::new(), limit).await?;
    let Some(out) = done.output else {
        bail!("Git did not finish within {} seconds", limit.as_secs());
    };
    if !out.status.success() {
        bail!(
            "git {}: {}",
            args.first().copied().unwrap_or_default(),
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

fn text(path: &Path) -> Result<&str> {
    path.to_str()
        .with_context(|| format!("Path is not valid text: {}", path.display()))
}

impl Hub {
    /// Create a room with a new worktree of the project in `folder`. The caller keeps this future
    /// alive to its end, or a half-made worktree stays behind.
    pub(crate) async fn create_worktree_room(
        self: &Arc<Self>,
        folder: &str,
        providers: &[NewRoomProvider],
    ) -> Result<RoomInfo> {
        self.create_worktree_room_with(folder, providers, ADD_LIMIT, || random_code(4))
            .await
    }

    async fn create_worktree_room_with(
        self: &Arc<Self>,
        folder: &str,
        providers: &[NewRoomProvider],
        limit: Duration,
        codes: impl FnMut() -> String,
    ) -> Result<RoomInfo> {
        let folder = normalize_folder(folder).to_string();
        if folder.is_empty() {
            bail!("Choose a project folder");
        }
        let team = labels::parse_room_providers(providers)?;
        // One at a time, so a failed creation never removes what another one made.
        let _creating = self.worktree_creation.lock().await;
        let noted = {
            let (folder, team) = (folder.clone(), team.clone());
            self.run_blocking(move |hub| {
                let conn = hub.conn();
                labels::load_label_names(&conn, &team)?;
                Ok(super::projects::project_by_folder(&conn, &folder)?.map(|(id, _)| id))
            })
            .await?
        };
        let source = Source::read(Path::new(&folder)).await?;
        let planned = self.plan_worktree(&source, codes).await?;

        let made = self
            .make_worktree_room(&source, &planned, folder, noted, team, limit)
            .await;
        if let Err(error) = made {
            discard_worktree(&source, &planned).await;
            return Err(error);
        }
        let code = planned.code.clone();
        self.run_blocking(move |hub| hub.room_info(&code)).await
    }

    /// Pick a room code whose path, worktree registration and branch are all free.
    async fn plan_worktree(
        self: &Arc<Self>,
        source: &Source,
        mut codes: impl FnMut() -> String,
    ) -> Result<Planned> {
        let parent = source.worktrees()?;
        let listed = source.git(&["worktree", "list", "--porcelain"]).await?;
        let registered: Vec<PathBuf> = listed
            .lines()
            .filter_map(|line| line.strip_prefix("worktree "))
            .map(|path| Path::new(path).components().collect())
            .collect();
        for _ in 0..CODE_ATTEMPTS {
            let code = codes();
            let planned = Planned {
                path: parent.join(&code),
                new_parent: !parent.exists(),
                code: code.clone(),
            };
            let used = self
                .run_blocking(move |hub| {
                    Ok(hub.conn().query_row(
                        "SELECT EXISTS(SELECT 1 FROM rooms WHERE code = ?1)",
                        [&code],
                        |r| r.get::<_, bool>(0),
                    )?)
                })
                .await?;
            let branch = format!("refs/heads/{}", planned.branch());
            if !used
                && !planned.path.exists()
                && !registered.contains(&planned.path)
                && source
                    .git(&["show-ref", "--verify", "--quiet", &branch])
                    .await
                    .is_err()
            {
                return Ok(planned);
            }
        }
        bail!("Could not find a free name for the worktree")
    }

    /// Add the worktree, then write the project, room and members in one transaction.
    async fn make_worktree_room(
        self: &Arc<Self>,
        source: &Source,
        planned: &Planned,
        folder: String,
        noted: Option<i64>,
        team: Vec<labels::ParsedProvider>,
        limit: Duration,
    ) -> Result<()> {
        let worktree = text(&planned.path)?.to_string();
        let branch = planned.branch();
        let add = ["worktree", "add", &worktree, "-b", &branch, &source.start];
        run_git(&source.git, &source.root, &add, limit).await?;

        let work: PathBuf = planned.path.join(&source.prefix).components().collect();
        let work = text(&work)?.to_string();
        let (code, start) = (planned.code.clone(), source.start.clone());
        self.run_blocking(move |hub| {
            let conn = hub.conn();
            let tx = conn.unchecked_transaction()?;
            let project_id = match noted {
                Some(id) => {
                    let current: Option<String> = tx
                        .query_row("SELECT folder FROM projects WHERE id = ?1", [id], |r| {
                            r.get(0)
                        })
                        .optional()?;
                    if current.as_deref().map(normalize_folder) != Some(folder.as_str()) {
                        bail!("The project changed while the worktree was created. Try again");
                    }
                    id
                }
                None => upsert_project(&tx, &folder)?,
            };
            let room = labels::insert_labels_room(&tx, &code, project_id, &work, &team)?;
            tx.execute(
                "UPDATE rooms SET folder = ?2, worktree = ?3, worktree_start = ?4 WHERE id = ?1",
                params![room, work, worktree, start],
            )?;
            tx.commit()?;
            Ok(())
        })
        .await
    }
}

/// Remove the worktree and branch that a failed creation made. Failures are logged: the reason
/// the creation failed is what the user needs to see.
async fn discard_worktree(source: &Source, planned: &Planned) {
    discard_checkout(source, &planned.path).await;
    discard_branch(source, &planned.branch()).await;
    if planned.new_parent
        && let Some(parent) = planned.path.parent()
    {
        // Refused while another room's worktree is still in it, which is as intended.
        if let Err(error) = std::fs::remove_dir(parent) {
            tracing::debug!(target: super::LOG_TARGET, %error, "Kept the worktrees folder");
        }
    }
}

async fn discard_checkout(source: &Source, path: &Path) {
    let Ok(text) = text(path) else {
        return;
    };
    let remove = ["worktree", "remove", "-f", "-f", text];
    if source.git(&remove).await.is_ok() || !path.exists() {
        return;
    }
    // The checkout stopped before Git recorded enough to remove it itself.
    if let Err(error) = std::fs::remove_dir_all(path) {
        tracing::warn!(target: super::LOG_TARGET, path = text, %error, "Could not remove the worktree folder");
    }
    if let Err(error) = source.git(&remove).await {
        tracing::warn!(target: super::LOG_TARGET, path = text, %error, "Could not remove the worktree record");
    }
}

async fn discard_branch(source: &Source, branch: &str) {
    let full = format!("refs/heads/{branch}");
    let found = source
        .git(&["show-ref", "--verify", "--quiet", &full])
        .await;
    if found.is_err() {
        return;
    }
    // Refused when the branch is no longer at the commit it started from.
    if let Err(error) = source
        .git(&["update-ref", "-d", &full, &source.start])
        .await
    {
        tracing::warn!(target: super::LOG_TARGET, %branch, %error, "Could not remove the worktree branch");
    }
}

#[cfg(test)]
mod tests;
