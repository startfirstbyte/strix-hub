//! Watch the project folders of active rooms for changes to Git branches,
//! GitHub pull requests, and canvas files.
//!
//! Poll every 10 seconds using `git status`, `gh` when present, and canvas modification times.
//! Post significant PR changes as room events.
//! Bump the canvas version when files change so the UI can refresh.

use std::{
    collections::HashMap,
    hash::{Hash, Hasher},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

use anyhow::{Result, bail};
use rusqlite::{OptionalExtension, params};
use serde::Serialize;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use crate::{
    git::{self, GitStatus, PrState},
    hub::{CONTEXT_BUDGET_TOKENS, Hub, insert_event, room_id},
    text,
};

/// The tracking loop is running every now and then.
pub(crate) const TICK: Duration = Duration::from_secs(10);
/// Periodic PR checks when the office is operational.
pub(crate) const PR_EVERY: Duration = Duration::from_secs(120);
/// A room is active if it was opened or received a message within this many seconds.
pub(crate) const ACTIVE_SECS: i64 = 3600;

/// The git and gh commands are on the machine.
#[derive(Clone, Default)]
pub struct Tools {
    pub git: Option<PathBuf>,
    pub gh: Option<PathBuf>,
}

impl Tools {
    pub(crate) fn find() -> Self {
        Self {
            git: std::env::var_os("STRIX_GIT")
                .map(PathBuf::from)
                .or_else(|| git::find_program("git")),
            gh: std::env::var_os("STRIX_GH")
                .map(PathBuf::from)
                .or_else(|| git::find_program("gh")),
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct PrView {
    pub repo: String,
    pub number: i64,
    pub(crate) linked_by: String,
    pub(crate) title: String,
    pub(crate) url: String,
    pub(crate) state: String,
    pub(crate) checks: String,
    pub(crate) failing: String,
    pub(crate) review: String,
    pub(crate) conflict: bool,
    pub(crate) additions: i64,
    pub(crate) deletions: i64,
    pub(crate) comments: i64,
    pub(crate) checked_at: Option<i64>,
}

impl PrView {
    fn state(&self) -> PrState {
        PrState {
            number: self.number,
            title: self.title.clone(),
            url: self.url.clone(),
            state: self.state.clone(),
            checks: self.checks.clone(),
            failing: self.failing.clone(),
            review: self.review.clone(),
            conflict: self.conflict,
            additions: self.additions,
            deletions: self.deletions,
            comments: self.comments,
        }
    }
}

/// The operating room has a project directory.
pub struct ActiveRoom {
    pub id: i64,
    pub folder: PathBuf,
}

impl Hub {
    /// Rooms are open, have directories, have messages or have been open for the past hour.
    pub fn active_rooms(&self) -> Result<Vec<ActiveRoom>> {
        let conn = self.conn();
        let mut stmt = conn.prepare(
            "SELECT r.id, p.folder FROM rooms r JOIN projects p ON p.id = r.project_id
             WHERE r.status = 'open' AND (
               COALESCE(r.last_opened_at, 0) > unixepoch() - ?1
               OR r.created_at > unixepoch() - ?1
               OR EXISTS(SELECT 1 FROM messages m WHERE m.room_id = r.id AND m.created_at > unixepoch() - ?1))",
        )?;
        let rows = stmt
            .query_map([ACTIVE_SECS], |r| {
                Ok(ActiveRoom {
                    id: r.get(0)?,
                    folder: PathBuf::from(r.get::<_, String>(1)?),
                })
            })?
            .collect::<Result<_, _>>()?;
        Ok(rows)
    }

    /// A separate directory of agents (worktree), other than a project directory.
    fn member_folders(&self, room: i64, project: &Path) -> Result<Vec<(i64, PathBuf)>> {
        let conn = self.conn();
        let mut stmt = conn.prepare(
            "SELECT id, folder FROM members WHERE room_id = ?1 AND status != 'removed' AND folder IS NOT NULL AND folder != ''",
        )?;
        let rows: Vec<(i64, String)> = stmt
            .query_map([room], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<Result<_, _>>()?;
        Ok(rows
            .into_iter()
            .map(|(id, f)| (id, PathBuf::from(f)))
            .filter(|(_, f)| f.is_dir() && !same_dir(f, project))
            .collect())
    }

    /// Returns true if the branch changes or pushes.
    pub fn save_git(&self, room: i64, s: &GitStatus, repo: Option<&str>) -> Result<bool> {
        let conn = self.conn();
        let old: Option<(Option<String>, i64, Option<String>)> = conn
            .query_row(
                "SELECT branch, ahead, repo FROM room_git WHERE room_id = ?1",
                [room],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        conn.execute(
            "INSERT INTO room_git(room_id, branch, upstream, ahead, behind, dirty, repo, checked_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, unixepoch())
             ON CONFLICT(room_id) DO UPDATE SET branch=excluded.branch, upstream=excluded.upstream,
               ahead=excluded.ahead, behind=excluded.behind, dirty=excluded.dirty,
               repo=COALESCE(excluded.repo, room_git.repo), checked_at=excluded.checked_at",
            params![room, s.branch, s.upstream, s.ahead, s.behind, s.dirty, repo],
        )?;
        Ok(match old {
            None => true,
            Some((branch, ahead, old_repo)) => {
                branch != s.branch || s.ahead < ahead || (old_repo.is_none() && repo.is_some())
            }
        })
    }

    fn set_member_branch(&self, member: i64, branch: Option<&str>) -> Result<()> {
        self.conn().execute(
            "UPDATE members SET git_branch = ?2 WHERE id = ?1",
            params![member, branch],
        )?;
        Ok(())
    }

    /// The GitHub repository and the branch, if you know what I mean.
    pub(crate) fn room_repo(&self, room: i64) -> Result<(Option<String>, Option<String>)> {
        Ok(self
            .conn()
            .query_row(
                "SELECT repo, branch FROM room_git WHERE room_id = ?1",
                [room],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?
            .unwrap_or((None, None)))
    }

    /// Put the PR in the room, return it if it's new to the room.
    pub fn link_pr(&self, room: i64, repo: &str, number: i64, by: &str) -> Result<bool> {
        if number <= 0 || !repo.contains('/') {
            bail!("A PR requires a repository in owner/name form and a PR number");
        }
        let n = self.conn().execute(
            "INSERT OR IGNORE INTO room_prs(room_id, repo, number, linked_by) VALUES (?1, ?2, ?3, ?4)",
            params![room, repo, number, by],
        )?;
        if n > 0 {
            self.kick_git(room);
        }
        Ok(n > 0)
    }

    /// Connect the mentioned PRs in the messages (GitHub link or `PR #n`).
    pub(crate) fn link_prs_from_text(&self, room: i64, body: &str, by: &str) -> Result<()> {
        let refs = text::pr_refs(body);
        if refs.is_empty() {
            return Ok(());
        }
        let (room_repo, _) = self.room_repo(room)?;
        for (repo, n) in refs {
            if let Some(repo) = repo.or_else(|| room_repo.clone()) {
                self.link_pr(room, &repo, n, by)?;
            }
        }
        Ok(())
    }

    /// Users attach PR by number (room repo) or link.
    pub fn link_pr_user(&self, code: &str, pr: &str) -> Result<String> {
        let rid = room_id(&self.conn(), code)?;
        let pr = pr.trim();
        let (repo, n) = match text::pr_refs(pr).into_iter().next() {
            Some(r) => r,
            None => (None, pr.trim_start_matches('#').parse().unwrap_or(0)),
        };
        let repo = match repo.or(self.room_repo(rid)?.0) {
            Some(r) => r,
            None => bail!("The room's GitHub repository is unknown. Use the full PR URL"),
        };
        self.link_pr(rid, &repo, n, "user")?;
        Ok(format!("{repo}#{n}"))
    }

    pub fn room_prs(&self, room: i64) -> Result<Vec<PrView>> {
        let conn = self.conn();
        let mut stmt = conn.prepare(
            "SELECT repo, number, linked_by, title, url, state, checks, failing, review, conflict, additions, deletions, comments, checked_at
             FROM room_prs WHERE room_id = ?1 ORDER BY state IN ('merged','closed'), number DESC",
        )?;
        let rows = stmt
            .query_map([room], |r| {
                Ok(PrView {
                    repo: r.get(0)?,
                    number: r.get(1)?,
                    linked_by: r.get(2)?,
                    title: r.get(3)?,
                    url: r.get(4)?,
                    state: r.get(5)?,
                    checks: r.get(6)?,
                    failing: r.get(7)?,
                    review: r.get(8)?,
                    conflict: r.get::<_, i64>(9)? != 0,
                    additions: r.get(10)?,
                    deletions: r.get(11)?,
                    comments: r.get(12)?,
                    checked_at: r.get(13)?,
                })
            })?
            .collect::<Result<_, _>>()?;
        Ok(rows)
    }

    /// Save the newly read PR status; record a line of events if there is a noticeable change.
    pub fn save_pr(
        &self,
        room: i64,
        repo: &str,
        p: &PrState,
        linked_by: &str,
    ) -> Result<Option<String>> {
        let old = self
            .room_prs(room)?
            .into_iter()
            .find(|v| v.repo == repo && v.number == p.number);
        // PR's on, but never read, it's new.
        let old_state = old
            .as_ref()
            .filter(|v| v.checked_at.is_some())
            .map(PrView::state);
        let change = git::pr_change(old_state.as_ref(), p);
        let conn = self.conn();
        conn.execute(
            "INSERT INTO room_prs(room_id, repo, number, linked_by, title, url, state, checks, failing, review, conflict, additions, deletions, comments, checked_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, unixepoch())
             ON CONFLICT(room_id, repo, number) DO UPDATE SET title=excluded.title, url=excluded.url, state=excluded.state,
               checks=excluded.checks, failing=excluded.failing, review=excluded.review, conflict=excluded.conflict,
               additions=excluded.additions, deletions=excluded.deletions, comments=excluded.comments, checked_at=excluded.checked_at",
            params![room, repo, p.number, linked_by, p.title, p.url, p.state, p.checks, p.failing, p.review,
                p.conflict as i64, p.additions, p.deletions, p.comments],
        )?;
        if let Some(text) = &change {
            insert_event(&conn, room, text)?;
        }
        Ok(change)
    }

    /// Ask for the next round's git and PR checks, not two minutes.
    pub(crate) fn kick_git(&self, room: i64) {
        crate::lock_or_recover(&self.git_kicked, "git_kicked").insert(room);
        self.git_kick.notify_one();
    }

    /// The number of canvas versions of the room (increases as the file in `.strix/canvas/` changes).
    pub fn canvas_version(&self, room: i64) -> i64 {
        crate::lock_or_recover(&self.canvas, "canvas")
            .get(&room)
            .map(|v| v.1)
            .unwrap_or(0)
    }

    fn note_canvas(&self, room: i64, fingerprint: u64) {
        let mut map = crate::lock_or_recover(&self.canvas, "canvas");
        let e = map.entry(room).or_insert((fingerprint, 0));
        if e.0 != fingerprint {
            *e = (fingerprint, e.1 + 1);
        }
    }

    /// Record the room's artboards and return the ones added or changed since the previous scan.
    /// The first scan after startup returns nothing, so unchanged artboards are never reported.
    /// `scan` orders overlapping scans of one room (the watch loop and a manual refresh): a
    /// snapshot older than the stored one is dropped so it cannot cause a repeated report.
    fn note_canvas_files(&self, room: i64, scan: u64, files: ArtboardStates) -> Vec<String> {
        let mut map = crate::lock_or_recover(&self.canvas_files, "canvas_files");
        if map.get(&room).is_some_and(|(seen, _)| *seen > scan) {
            return vec![];
        }
        let Some((_, old)) = map.insert(room, (scan, files.clone())) else {
            return vec![];
        };
        let mut changed: Vec<String> = files
            .into_iter()
            .filter(|(path, state)| old.get(path) != Some(state))
            .map(|(path, _)| path)
            .collect();
        changed.sort();
        changed
    }

    /// Estimates of the fixed portion of the context pack (room target, role guide or label).
    fn context_estimate(&self, room: i64) -> Result<usize> {
        let conn = self.conn();
        let mut parts: Vec<String> = vec![];
        parts.push(conn.query_row("SELECT goal FROM rooms WHERE id=?1", [room], |r| r.get(0))?);
        for sql in [
            "SELECT DISTINCT ro.instructions FROM members m JOIN roles ro ON ro.id = m.role_id WHERE m.room_id = ?1 AND m.status != 'removed'",
            "SELECT DISTINCT l.instructions FROM member_labels ml JOIN labels l ON l.id = ml.label_id JOIN members m ON m.id = ml.member_id WHERE m.room_id = ?1 AND m.status != 'removed'",
        ] {
            let mut stmt = conn.prepare(sql)?;
            let rows: Vec<String> = stmt
                .query_map([room], |r| r.get(0))?
                .collect::<Result<_, _>>()?;
            parts.extend(rows);
        }
        Ok(parts.iter().map(|p| text::estimate_tokens(p)).sum())
    }

    /// All the information for popover Environment and changes.
    pub fn environment(&self, code: &str) -> Result<Value> {
        let info = self.room_info(code)?;
        let rid = info.id;
        let git: Option<Value> = self
            .conn()
            .query_row(
                "SELECT branch, upstream, ahead, behind, dirty, repo, checked_at FROM room_git WHERE room_id=?1",
                [rid],
                |r| {
                    Ok(json!({
                        "branch": r.get::<_, Option<String>>(0)?,
                        "upstream": r.get::<_, Option<String>>(1)?,
                        "ahead": r.get::<_, i64>(2)?,
                        "behind": r.get::<_, i64>(3)?,
                        "dirty": r.get::<_, i64>(4)?,
                        "repo": r.get::<_, Option<String>>(5)?,
                        "checked_at": r.get::<_, i64>(6)?,
                    }))
                },
            )
            .optional()?;
        let members: Vec<Value> = {
            let conn = self.conn();
            let mut stmt = conn.prepare(
                "SELECT m.id, m.label, ro.name, m.status, m.folder, m.git_branch, m.app, m.slept_at IS NOT NULL FROM members m
                 LEFT JOIN roles ro ON ro.id = m.role_id WHERE m.room_id = ?1 AND m.status != 'removed' ORDER BY m.id",
            )?;
            stmt.query_map([rid], |r| {
                Ok(json!({
                    "id": r.get::<_, i64>(0)?,
                    "label": r.get::<_, String>(1)?,
                    "role": r.get::<_, Option<String>>(2)?,
                    "status": r.get::<_, String>(3)?,
                    "folder": r.get::<_, Option<String>>(4)?,
                    "branch": r.get::<_, Option<String>>(5)?,
                    "app": r.get::<_, String>(6)?,
                    "asleep": r.get::<_, bool>(7)?,
                }))
            })?
            .collect::<Result<_, _>>()?
        };
        let connected = members
            .iter()
            .filter(|m| {
                // The sleeper window was told to close: not counting as being connected.
                m["asleep"] != true
                    && matches!(
                        m["status"].as_str(),
                        Some("waiting" | "working" | "waiting_role")
                    )
            })
            .count();
        Ok(json!({
            "room": info.code,
            "project": info.project,
            "project_id": info.project_id,
            "folder": info.folder,
            "git": git,
            "agents": members.len(),
            "agents_connected": connected,
            "members": members,
            // The room-wide indicator uses the fallback fresh briefing budget.
            "context": {"used": self.context_estimate(rid)?, "budget": CONTEXT_BUDGET_TOKENS},
            "prs": self.room_prs(rid)?,
            "canvas_version": self.canvas_version(rid),
            "pending_permissions": self.pending_permission_count(rid)?,
        }))
    }
}

fn same_dir(a: &Path, b: &Path) -> bool {
    match (a.canonicalize(), b.canonicalize()) {
        (Ok(x), Ok(y)) => x == y,
        _ => a == b,
    }
}

/// Fingerprint of `.strix/canvas/`: name, size, and modification time of the .html artboards
/// and of the `_kit/*.css` stylesheets injected into them.
#[cfg(test)]
pub(crate) fn canvas_fingerprint(folder: &Path) -> u64 {
    canvas_state(folder).0
}

/// Orders canvas scans so an older snapshot never replaces a newer one.
static CANVAS_SCAN: AtomicU64 = AtomicU64::new(1);

/// Size and modification time of each artboard, keyed by `page/file`.
pub(crate) type ArtboardStates = HashMap<String, (u64, i64)>;
/// The scan number that produced the stored states, and the states.
pub(crate) type ArtboardScan = (u64, ArtboardStates);

/// The canvas fingerprint and each artboard's (size, modification time) keyed by `page/file`.
/// Artboards in the `_kit` page are left out of the map because the kit lint skips them.
fn canvas_state(folder: &Path) -> (u64, ArtboardStates) {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    let mut files_by_path = HashMap::new();
    for (page, files) in crate::files::canvas_pages(folder) {
        page.hash(&mut h);
        for f in files {
            f.file.hash(&mut h);
            f.bytes.hash(&mut h);
            f.modified.hash(&mut h);
            if page != crate::files::KIT_DIR {
                files_by_path.insert(format!("{page}/{}", f.file), (f.bytes, f.modified));
            }
        }
    }
    crate::files::kit_styles(folder).hash(&mut h);
    (h.finish(), files_by_path)
}

/// Lint changed artboards against the design kit rules (#64), one event line per artboard with
/// problems. Runs only for projects that already have `_kit/`.
fn lint_changed_artboards(folder: &Path, changed: &[String]) -> Vec<String> {
    use crate::design_rules;
    if changed.is_empty() || !design_rules::has_kit(folder) {
        return vec![];
    }
    let dir = crate::files::canvas_dir_name(folder);
    changed
        .iter()
        .filter_map(|rel| {
            let path = folder.join(dir).join(rel);
            let meta = std::fs::metadata(&path).ok()?;
            if meta.len() > crate::files::MAX_CANVAS_BYTES {
                return None;
            }
            let html = String::from_utf8_lossy(&std::fs::read(&path).ok()?).into_owned();
            let problems = design_rules::lint_artboard(&html, &|name| {
                design_rules::project_kit_classes(folder, name)
            });
            (!problems.is_empty())
                .then(|| format!("Design kit check: {dir}/{rel}: {}.", problems.join("; ")))
        })
        .collect()
}

/// Update the canvas version and report design kit problems in changed artboards.
async fn check_canvas(hub: &Hub, room: &ActiveRoom) -> Result<()> {
    let scan = CANVAS_SCAN.fetch_add(1, Ordering::Relaxed);
    let (fp, files) = tokio::task::spawn_blocking({
        let f = room.folder.clone();
        move || canvas_state(&f)
    })
    .await?;
    hub.note_canvas(room.id, fp);
    let changed = hub.note_canvas_files(room.id, scan, files);
    if !changed.is_empty() {
        // The kit lint is advisory: a failure must not skip the git and PR checks below.
        let reports = tokio::task::spawn_blocking({
            let f = room.folder.clone();
            move || lint_changed_artboards(&f, &changed)
        })
        .await
        .unwrap_or_else(|e| {
            tracing::warn!(room = room.id, "design kit lint failed: {e}");
            vec![]
        });
        for report in reports {
            if let Err(e) = hub.event(room.id, &report) {
                tracing::warn!(room = room.id, "design kit event failed: {e}");
            }
        }
    }
    Ok(())
}

/// Check a room: git of the project directory and of each agent, PR if it's deadline, canvas.
pub async fn check_room(
    hub: &Hub,
    tools: &Tools,
    room: &ActiveRoom,
    force_prs: bool,
) -> Result<bool> {
    let folder = &room.folder;
    check_canvas(hub, room).await?;

    let Some(gitp) = &tools.git else {
        return Ok(false);
    };
    let Some(status) = git::status(gitp, folder).await else {
        return Ok(false);
    };
    let (known_repo, _) = hub.room_repo(room.id)?;
    let repo = match known_repo {
        Some(r) => Some(r),
        None => git::github_repo(gitp, folder).await,
    };
    let moved = hub.save_git(room.id, &status, repo.as_deref())?;
    for (member, dir) in hub.member_folders(room.id, folder)? {
        let b = git::status(gitp, &dir).await.and_then(|s| s.branch);
        hub.set_member_branch(member, b.as_deref())?;
    }

    let (Some(gh), Some(repo)) = (&tools.gh, repo) else {
        return Ok(false);
    };
    if !(force_prs || moved) {
        return Ok(false);
    }
    check_prs(hub, gh, room, &repo, status.branch.as_deref()).await?;
    Ok(true)
}

/// Link the pull requests of the current branch, then refresh the other linked ones.
async fn check_prs(
    hub: &Hub,
    gh: &Path,
    room: &ActiveRoom,
    repo: &str,
    branch: Option<&str>,
) -> Result<()> {
    let mut seen: Vec<i64> = vec![];
    if let Some(branch) = branch {
        for p in git::prs_for_branch(gh, &room.folder, repo, branch).await? {
            seen.push(p.number);
            hub.save_pr(room.id, repo, &p, "branch")?;
        }
    }
    for v in hub.room_prs(room.id)? {
        // PR is closed or merged, don't ask.
        if seen.contains(&v.number)
            || (v.checked_at.is_some() && matches!(v.state.as_str(), "merged" | "closed"))
        {
            continue;
        }
        match git::pr(gh, &room.folder, &v.repo, v.number).await {
            Ok(p) => {
                hub.save_pr(room.id, &v.repo, &p, &v.linked_by)?;
            }
            Err(e) => tracing::debug!("Could not read PR {}#{}: {e}", v.repo, v.number),
        }
    }
    Ok(())
}

/// Just get a room. `strix env --refresh`The button is refreshed.
///
/// Git is still saved when reading the PR error (not logged in to `gh`, offline); that error is
/// return as a warning instead of ruining the whole renovation.
pub(crate) async fn refresh_room(hub: &Hub, tools: &Tools, code: &str) -> Result<Option<String>> {
    let info = hub.room_info(code)?;
    let Some(folder) = info.folder else {
        bail!("The room has no project folder");
    };
    let room = ActiveRoom {
        id: info.id,
        folder: PathBuf::from(folder),
    };
    Ok(check_room(hub, tools, &room, true)
        .await
        .err()
        .map(|e| e.to_string()))
}

/// What the loop remembers about each room between rounds.
#[derive(Default)]
struct WatchState {
    last_pr: HashMap<i64, Instant>,
    /// The last logged error, so a failure that repeats in the next round is not logged again.
    warned: HashMap<i64, String>,
}

impl WatchState {
    async fn check_active_rooms(&mut self, hub: &Hub, tools: &Tools) {
        let rooms = match hub.active_rooms() {
            Ok(r) => r,
            Err(e) => {
                tracing::warn!("Could not read active rooms: {e}");
                vec![]
            }
        };
        let kicked: Vec<i64> = crate::lock_or_recover(&hub.git_kicked, "git_kicked")
            .drain()
            .collect();
        for room in &rooms {
            self.check(hub, tools, room, kicked.contains(&room.id))
                .await;
        }
    }

    async fn check(&mut self, hub: &Hub, tools: &Tools, room: &ActiveRoom, kicked: bool) {
        let due = self
            .last_pr
            .get(&room.id)
            .is_none_or(|t| t.elapsed() >= PR_EVERY);
        match check_room(hub, tools, room, due || kicked).await {
            Ok(checked) => {
                if checked {
                    self.last_pr.insert(room.id, Instant::now());
                }
                self.warned.remove(&room.id);
            }
            Err(e) => {
                let msg = e.to_string();
                if self.warned.get(&room.id) != Some(&msg) {
                    tracing::warn!("Could not watch room {}: {msg}", room.id);
                    self.warned.insert(room.id, msg);
                }
                self.last_pr.insert(room.id, Instant::now());
            }
        }
    }
}

/// The tracking loop runs in the background until `ct` is destroyed.
pub(crate) async fn watch_loop(hub: Arc<Hub>, tools: Tools, ct: CancellationToken) {
    if tools.git.is_none() {
        tracing::warn!("Git was not found. Skipping branch and PR tracking");
    } else if tools.gh.is_none() {
        tracing::info!("The GitHub CLI was not found. Skipping PR status");
    }
    let mut state = WatchState::default();
    loop {
        state.check_active_rooms(&hub, &tools).await;
        tokio::select! {
            _ = ct.cancelled() => break,
            _ = tokio::time::sleep(TICK) => {}
            _ = hub.git_kick.notified() => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn canvas_fingerprint_tracks_kit_stylesheets() {
        let dir = tempfile::tempdir().unwrap();
        let c = dir.path().join(".strix/canvas");
        std::fs::create_dir_all(c.join("home")).unwrap();
        std::fs::create_dir_all(c.join("_kit")).unwrap();
        std::fs::write(c.join("home/Main.html"), "<p>hi</p>").unwrap();
        let before = canvas_fingerprint(dir.path());
        std::fs::write(c.join("_kit/kit.css"), ":root{--ink:#111}").unwrap();
        let with_kit = canvas_fingerprint(dir.path());
        assert_ne!(before, with_kit, "adding kit.css changes the fingerprint");
        std::fs::write(c.join("_kit/kit.css"), ":root{--ink:#111111}").unwrap();
        assert_ne!(
            with_kit,
            canvas_fingerprint(dir.path()),
            "editing kit.css changes it"
        );
        // Non-CSS files in _kit/ are ignored.
        let stable = canvas_fingerprint(dir.path());
        std::fs::write(c.join("_kit/notes.txt"), "x").unwrap();
        assert_eq!(stable, canvas_fingerprint(dir.path()));
    }

    #[test]
    fn kit_lint_reports_only_changed_artboards_once() {
        let hub = Hub::new(
            crate::db::open_in_memory().unwrap(),
            "http://127.0.0.1:7777",
        );
        let dir = tempfile::tempdir().unwrap();
        let c = dir.path().join(".strix/canvas");
        std::fs::create_dir_all(c.join("home")).unwrap();
        std::fs::create_dir_all(c.join("_kit")).unwrap();
        std::fs::write(c.join("_kit/kit.css"), ".btn{}").unwrap();
        std::fs::write(
            c.join("_kit/Components.html"),
            "<style>.btn{color:#fff}</style>",
        )
        .unwrap();
        std::fs::write(c.join("home/Old.html"), "<p>no kit</p>").unwrap();
        let scan = || {
            let (_, files) = canvas_state(dir.path());
            let scan = CANVAS_SCAN.fetch_add(1, Ordering::Relaxed);
            let changed = hub.note_canvas_files(7, scan, files);
            (
                changed.clone(),
                lint_changed_artboards(dir.path(), &changed),
            )
        };

        // The first scan after startup reports nothing, even for an artboard without the kit.
        assert_eq!(scan(), (vec![], vec![]));
        // A clean new artboard is seen as changed but has no problems.
        std::fs::write(
            c.join("home/Clean.html"),
            r#"<meta name="strix:kit" content="kit.css"><div class="btn">x</div>"#,
        )
        .unwrap();
        assert_eq!(scan(), (vec!["home/Clean.html".to_string()], vec![]));
        // A changed artboard with problems yields exactly one event line; unchanged ones stay quiet.
        std::fs::write(
            c.join("home/Bad.html"),
            r#"<style>.btn{color:#123456}</style>"#,
        )
        .unwrap();
        let (changed, reports) = scan();
        assert_eq!(changed, ["home/Bad.html"]);
        assert_eq!(
            reports,
            [
                "Design kit check: .strix/canvas/home/Bad.html: missing <meta name=\"strix:kit\" content=\"kit.css\">; hard-coded colors (#123456)."
            ]
        );
        assert_eq!(scan(), (vec![], vec![]));

        // Without _kit/ the lint is off.
        std::fs::remove_dir_all(c.join("_kit")).unwrap();
        std::fs::write(c.join("home/Bad.html"), "<style>.a{color:#000}</style>").unwrap();
        let (changed, reports) = scan();
        assert_eq!(changed, ["home/Bad.html"]);
        assert!(reports.is_empty(), "{reports:?}");

        // An older overlapping scan cannot replace newer state and cause a repeated report.
        std::fs::write(c.join("home/Late.html"), "<p>v1</p>").unwrap();
        let older = CANVAS_SCAN.fetch_add(1, Ordering::Relaxed);
        let (_, stale) = canvas_state(dir.path());
        std::fs::write(c.join("home/Late.html"), "<p>v2 longer</p>").unwrap();
        assert_eq!(scan().0, ["home/Late.html"]);
        assert!(hub.note_canvas_files(7, older, stale).is_empty());
        assert_eq!(scan(), (vec![], vec![]));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn watch_loop_checks_prs_when_due_or_kicked_and_skips_repeated_warnings() {
        use std::os::unix::fs::PermissionsExt;
        use tracing::instrument::WithSubscriber;

        crate::keep_debug_callsites_enabled();
        let dir = tempfile::tempdir().unwrap();
        let project = dir.path().join("project");
        std::fs::create_dir_all(&project).unwrap();
        // Git reports a branch. The GitHub CLI logs each call, then fails.
        let script = |name: &str, body: &str| {
            let path = dir.path().join(name);
            std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
            path
        };
        let calls = dir.path().join("calls");
        let git = script(
            "git",
            "case \"$*\" in *status*) printf '# branch.oid abc\\n# branch.head main\\n' ;; *) exit 1 ;; esac",
        );
        let gh = script(
            "gh",
            &format!(
                "echo call >> '{}'; echo offline >&2; exit 1",
                calls.display()
            ),
        );
        let count = || {
            std::fs::read_to_string(&calls)
                .unwrap_or_default()
                .lines()
                .count()
        };
        let hub = Arc::new(Hub::new(
            crate::db::open_in_memory().unwrap(),
            "http://127.0.0.1:7777",
        ));
        let room = hub
            .create_room("", "Watch", Some(project.to_str().unwrap()), "review")
            .unwrap();
        hub.save_git(
            room.id,
            &GitStatus {
                branch: Some("main".into()),
                ..Default::default()
            },
            Some("owner/repo"),
        )
        .unwrap();

        let capture = tempfile::NamedTempFile::new().unwrap();
        let subscriber = tracing_subscriber::fmt()
            .with_ansi(false)
            .with_writer(capture.reopen().unwrap())
            .finish();
        let cancel = CancellationToken::new();
        let tools = Tools {
            git: Some(git),
            gh: Some(gh),
        };
        let looped = watch_loop(hub.clone(), tools, cancel.clone()).with_subscriber(subscriber);
        let wait_for = |calls: usize| async move {
            while count() < calls {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        };
        tokio::time::timeout(Duration::from_secs(20), async {
            tokio::join!(looped, async {
                wait_for(1).await;
                // A second failure in a row is not logged again.
                hub.kick_git(room.id);
                wait_for(2).await;
                // A wake without a kicked room skips the PR check. That round succeeds, so the
                // next failure is logged again.
                tokio::time::sleep(Duration::from_millis(300)).await;
                hub.git_kick.notify_one();
                tokio::time::sleep(Duration::from_millis(300)).await;
                assert_eq!(count(), 2);
                hub.kick_git(room.id);
                wait_for(3).await;
                cancel.cancel();
            })
        })
        .await
        .unwrap();
        assert_eq!(count(), 3);
        assert!(hub.git_kicked.lock().unwrap().is_empty());
        let log = std::fs::read_to_string(capture.path()).unwrap();
        assert_eq!(log.matches("Could not watch room").count(), 2, "{log}");
    }

    #[test]
    fn context_estimate_sums_distinct_label_instructions() {
        let hub = Hub::new(
            crate::db::open_in_memory().unwrap(),
            "http://127.0.0.1:7777",
        );
        let goal = "Add label-based assignments";
        let room = hub.create_room("", goal, None, "review").unwrap();
        let (plan_instr, code_instr): (String, String) = {
            let conn = hub.conn();
            conn.execute("UPDATE rooms SET flow = 'labels' WHERE id = ?1", [room.id])
                .unwrap();
            let (pid, pi): (i64, String) = conn
                .query_row(
                    "SELECT id, instructions FROM labels WHERE name = 'Planning'",
                    [],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .unwrap();
            let (cid, ci): (i64, String) = conn
                .query_row(
                    "SELECT id, instructions FROM labels WHERE name = 'Code'",
                    [],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .unwrap();
            conn.execute(
                "INSERT INTO members(room_id, app, label, session_key, status) VALUES (?1, 'claude_code', 'Claude', 'mk_c', 'waiting')",
                [room.id],
            )
            .unwrap();
            let c_id = conn.last_insert_rowid();
            conn.execute(
                "INSERT INTO members(room_id, app, label, session_key, status) VALUES (?1, 'antigravity', 'Antigravity', 'mk_a', 'waiting')",
                [room.id],
            )
            .unwrap();
            let a_id = conn.last_insert_rowid();
            for (mid, lid) in [(c_id, pid), (c_id, cid), (a_id, cid)] {
                conn.execute(
                    "INSERT INTO member_labels(member_id, label_id) VALUES (?1, ?2)",
                    params![mid, lid],
                )
                .unwrap();
            }
            (pi, ci)
        };
        let want = text::estimate_tokens(goal)
            + text::estimate_tokens(&plan_instr)
            + text::estimate_tokens(&code_instr);
        assert_eq!(hub.context_estimate(room.id).unwrap(), want);

        let env = hub.environment(&room.code).unwrap();
        assert_eq!(env["context"]["used"], want);
        let members = env["members"].as_array().unwrap();
        assert_eq!(members.len(), 2);
        assert!(members[0]["role"].is_null());
        assert_eq!(members[0]["label"], "Claude");

        // Members left the room without contributing label instructions.
        hub.conn()
            .execute(
                "UPDATE members SET status = 'removed' WHERE session_key = 'mk_c'",
                [],
            )
            .unwrap();
        let want_after_remove = text::estimate_tokens(goal) + text::estimate_tokens(&code_instr);
        assert_eq!(hub.context_estimate(room.id).unwrap(), want_after_remove);
    }
}
