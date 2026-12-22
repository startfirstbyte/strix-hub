use std::{
    collections::{BTreeMap, HashSet},
    path::{Component, Path, PathBuf},
    time::UNIX_EPOCH,
};

use anyhow::{Context, Result, bail};
use rusqlite::params;
use serde::Serialize;
use unicode_normalization::{UnicodeNormalization, char::is_combining_mark};

use super::{AttachmentView, MAX_ATTACHMENT_BYTES, mime_for, sha256_file};
use crate::{
    hub::{Hub, room_id},
    watch::Tools,
};

const LIMIT: usize = 200;

#[derive(Clone, Serialize)]
struct ProjectEntry {
    name: String,
    path: String,
    dir: bool,
    bytes: Option<u64>,
    modified: Option<u64>,
    ignored: bool,
    sensitive: bool,
}

#[derive(Serialize)]
pub(crate) struct ProjectFiles {
    dir: String,
    entries: Vec<ProjectEntry>,
    recent: Vec<ProjectEntry>,
    truncated: bool,
}

fn permitted_relative(path: &str) -> bool {
    !path.contains(['\\', ':', '\0'])
        && path.split('/').all(|part| {
            !part.is_empty() && part != "." && part != ".." && !part.eq_ignore_ascii_case(".git")
        })
        && Path::new(path)
            .components()
            .all(|part| matches!(part, Component::Normal(_)))
}

/// Resolve a project-relative path with forward slashes to its canonical file or folder.
///
/// `root` must already be canonical. Fails for an absolute path, `..`, Git metadata, a missing path
/// and a path, symlink included, that leaves `root`.
pub(crate) fn resolve(root: &Path, path: &str) -> Result<PathBuf> {
    if !permitted_relative(path) {
        bail!("Choose a relative path inside the project folder");
    }
    let full = root
        .join(path)
        .canonicalize()
        .context("File or folder no longer exists")?;
    let inside = full.strip_prefix(root).ok().and_then(Path::to_str);
    if !inside.is_some_and(|relative| {
        permitted_relative(&relative.replace(std::path::MAIN_SEPARATOR, "/"))
    }) {
        bail!("This path points outside the project folder or into Git metadata");
    }
    Ok(full)
}

/// Whether a file name usually holds secrets, such as `.env`, a private key or a credentials file.
pub(crate) fn sensitive(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    if matches!(name.as_str(), ".env.example" | ".env.sample") {
        return false;
    }
    matches!(name.as_str(), ".env" | "token")
        || [".env.", "id_rsa", "id_ed25519"]
            .iter()
            .any(|prefix| name.starts_with(prefix))
        || [".pem", ".key", ".pfx", ".p12"]
            .iter()
            .any(|suffix| name.ends_with(suffix))
        || (name.starts_with("credentials") && name.ends_with(".json"))
}

fn entry(root: &Path, path: &str, ignored: bool) -> Option<ProjectEntry> {
    let full = resolve(root, path).ok()?;
    let meta = full.metadata().ok()?;
    let name = path.rsplit('/').next()?.to_owned();
    if !meta.is_dir() && !meta.is_file() {
        return None;
    }
    Some(ProjectEntry {
        sensitive: meta.is_file()
            && (sensitive(&name)
                || full
                    .file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(sensitive)),
        name,
        path: path.to_owned(),
        dir: meta.is_dir(),
        bytes: meta.is_file().then_some(meta.len()),
        modified: meta
            .modified()
            .ok()
            .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
            .map(|time| time.as_secs()),
        ignored,
    })
}

fn read_tree(root: &Path, dir: &str, recursive: bool, show_ignored: bool) -> Result<Vec<String>> {
    let mut paths = Vec::new();
    let mut pending = vec![dir.to_owned()];
    while let Some(folder) = pending.pop() {
        let full = if folder.is_empty() {
            root.to_path_buf()
        } else {
            resolve(root, &folder)?
        };
        for child in std::fs::read_dir(full).context("Could not read project folder")? {
            let child = child?;
            let Some(name) = child.file_name().into_string().ok() else {
                continue;
            };
            if name.eq_ignore_ascii_case(".git")
                || (!show_ignored
                    && (name.starts_with('.')
                        || matches!(name.as_str(), "node_modules" | "target" | "dist" | "build")))
            {
                continue;
            }
            let path = if folder.is_empty() {
                name
            } else {
                format!("{folder}/{name}")
            };
            if recursive && child.file_type()?.is_dir() {
                pending.push(path.clone());
            }
            paths.push(path);
        }
    }
    Ok(paths)
}

fn search_key(value: &str) -> String {
    value
        .nfd()
        .filter(|ch| !is_combining_mark(*ch))
        .flat_map(char::to_lowercase)
        .map(|ch| if ch == 'đ' { 'd' } else { ch })
        .collect()
}

fn build_listing(
    root: &Path,
    dir: String,
    query: &str,
    show_ignored: bool,
    git: Option<HashSet<String>>,
) -> Result<ProjectFiles> {
    if !dir.is_empty() && !resolve(root, &dir)?.is_dir() {
        bail!("Choose a project folder");
    }
    let search = search_key(query.trim());
    let listing_dir = if search.is_empty() { dir.as_str() } else { "" };
    let prefix = if listing_dir.is_empty() {
        String::new()
    } else {
        format!("{listing_dir}/")
    };
    let include_recent = dir.is_empty() && search.is_empty();
    let mut paths = BTreeMap::new();
    if let Some(files) = &git
        && !show_ignored
    {
        for file in files {
            if !permitted_relative(file) || resolve(root, file).is_err() {
                continue;
            }
            if let Some(relative) = file.strip_prefix(&prefix) {
                let item = if search.is_empty() {
                    relative.split('/').next().unwrap_or_default()
                } else {
                    relative
                };
                paths.insert(format!("{prefix}{item}"), false);
            }
        }
    } else {
        let listed_folders: HashSet<&str> = git
            .iter()
            .flatten()
            .flat_map(|file| file.match_indices('/').map(|(index, _)| &file[..index]))
            .collect();
        for path in read_tree(root, listing_dir, !search.is_empty(), show_ignored)? {
            let ignored = git.as_ref().is_some_and(|files| {
                !files.contains(&path) && !listed_folders.contains(path.as_str())
            });
            paths.insert(path, ignored);
        }
    }
    let mut entries: Vec<_> = paths
        .into_iter()
        .filter_map(|(path, ignored)| entry(root, &path, ignored))
        .collect();
    entries.retain(|item| {
        search.is_empty() || (!item.dir && search_key(&item.path).contains(&search))
    });
    entries.sort_by_cached_key(|item| {
        (
            !search.is_empty() && !search_key(&item.name).contains(&search),
            !item.dir,
            search_key(&item.path),
        )
    });
    let truncated = entries.len() > LIMIT;
    entries.truncate(LIMIT);

    let mut recent = Vec::new();
    if include_recent {
        let paths: Vec<_> = match git {
            Some(files) => files.into_iter().collect(),
            None => read_tree(root, "", true, false)?,
        };
        recent = paths
            .iter()
            .filter_map(|path| entry(root, path, false))
            .filter(|item| !item.dir)
            .collect();
        recent.sort_by(|a, b| {
            b.modified
                .cmp(&a.modified)
                .then_with(|| a.path.cmp(&b.path))
        });
        recent.truncate(5);
    }
    Ok(ProjectFiles {
        dir,
        entries,
        recent,
        truncated,
    })
}

impl Hub {
    fn project_file_root(&self, code: &str) -> Result<(i64, PathBuf)> {
        let room = room_id(&self.conn(), code)?;
        let root = self
            .project_folder(room)?
            .context("Room has no project folder")?;
        Ok((
            room,
            root.canonicalize()
                .context("Could not open project folder")?,
        ))
    }

    #[cfg(test)]
    pub(crate) async fn project_files(
        &self,
        code: &str,
        dir: String,
        query: String,
        ignored: bool,
    ) -> Result<ProjectFiles> {
        let (_, root) = self.project_file_root(code)?;
        list_project_files_in_root(root, dir, query, ignored).await
    }

    pub(crate) async fn project_files_blocking(
        self: &std::sync::Arc<Self>,
        code: String,
        dir: String,
        query: String,
        ignored: bool,
    ) -> Result<ProjectFiles> {
        let (_, root) = self
            .run_blocking(move |h| h.project_file_root(&code))
            .await?;
        list_project_files_in_root(root, dir, query, ignored).await
    }

    pub(crate) fn link_project_file(
        &self,
        code: &str,
        path: &str,
        confirmed: bool,
    ) -> Result<AttachmentView> {
        let _files = crate::lock_or_recover(&self.files, "files");
        let (room, root) = self.project_file_root(code)?;
        let full = resolve(&root, path)?;
        let meta = full.metadata()?;
        if !meta.is_file() {
            bail!("Choose a regular project file");
        }
        if meta.len() > MAX_ATTACHMENT_BYTES {
            bail!("File exceeds {} MB", MAX_ATTACHMENT_BYTES / 1024 / 1024);
        }
        let name = path.rsplit('/').next().context("Missing file name")?;
        if !confirmed
            && (sensitive(name)
                || full
                    .file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(sensitive))
        {
            bail!("Confirm before linking a sensitive file");
        }
        let sha256 = sha256_file(&full)?;
        let mime = mime_for(name);
        let bytes = meta.len() as i64;
        let (id, created_at) = self.conn().query_row(
            "INSERT INTO attachments(room_id, path, name, mime, bytes, sha256, linked)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, 1) RETURNING id, created_at",
            params![room, path, name, mime, bytes, sha256],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        Ok(AttachmentView {
            id,
            created_at,
            path: path.to_owned(),
            name: name.to_owned(),
            mime: mime.to_owned(),
            sha256,
            bytes,
            linked: true,
            message_id: None,
            from: None,
            note: None,
        })
    }
}

async fn list_project_files_in_root(
    root: PathBuf,
    dir: String,
    query: String,
    ignored: bool,
) -> Result<ProjectFiles> {
    let git = if let Some(git) = Tools::find().git {
        crate::git::run(
            &git,
            &[
                "ls-files",
                "--cached",
                "--others",
                "--exclude-standard",
                "-z",
                "--",
                ".",
            ],
            &root,
        )
        .await
        .ok()
        .map(|output| {
            output
                .split('\0')
                .filter(|path| !path.is_empty())
                .map(str::to_owned)
                .collect()
        })
    } else {
        None
    };
    tokio::task::spawn_blocking(move || build_listing(&root, dir, &query, ignored, git)).await?
}
