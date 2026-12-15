use super::*;

pub(super) const MAX_FILE_BYTES: usize = 256 * 1024;

pub(super) fn project_file(root: &Path, relative: &str) -> Result<PathBuf> {
    resolve_project_path(root, relative, PathAccess::Read)
}

pub(super) enum PathAccess {
    Read,
    Create,
    SharedAttachment,
}

pub(super) fn resolve_project_path(
    root: &Path,
    relative: &str,
    access: PathAccess,
) -> Result<PathBuf> {
    let create_parents = matches!(access, PathAccess::Create);
    let mut target = root.canonicalize()?;
    ensure!(!relative.is_empty(), "Missing file path");
    let mut parts = Path::new(relative).components().peekable();
    while let Some(part) = parts.next() {
        let Component::Normal(name) = part else {
            anyhow::bail!("Expected a relative project path");
        };
        let text = name.to_str().context("Invalid file name")?;
        ensure!(
            !text.contains(':')
                && !text.ends_with([' ', '.'])
                && (!text.eq_ignore_ascii_case(".strix")
                    || (matches!(access, PathAccess::SharedAttachment)
                        && text == ".strix"
                        && target == root))
                && ![".git", ".hg", ".svn"]
                    .iter()
                    .any(|s| text.eq_ignore_ascii_case(s)),
            "Protected project path"
        );
        target.push(name);
        if create_parents && parts.peek().is_some() {
            match fs::create_dir(&target) {
                Ok(()) => {}
                Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(err) => return Err(err.into()),
            }
        }
        match target.symlink_metadata() {
            Ok(meta) => {
                ensure!(
                    parts.peek().is_none() || meta.is_dir(),
                    "Expected a directory"
                );
                ensure!(!meta.is_symlink(), "Links are not supported");
                #[cfg(windows)]
                {
                    use std::os::windows::fs::MetadataExt;
                    ensure!(
                        meta.file_attributes() & 0x400 == 0,
                        "Reparse points are not supported"
                    );
                }
                ensure!(target.canonicalize()? == target, "Ambiguous project path");
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound && !create_parents => {}
            Err(err) if err.kind() == std::io::ErrorKind::NotFound && parts.peek().is_none() => {}
            Err(err) => return Err(err.into()),
        }
    }
    Ok(target)
}

pub(super) fn project_text(bytes: &[u8]) -> Result<&str> {
    ensure!(!bytes.contains(&0), "Text files cannot contain NUL bytes");
    std::str::from_utf8(bytes).context("Expected a UTF-8 text file")
}

pub(super) fn snapshot(path: &Path) -> Result<Option<Vec<u8>>> {
    match path.symlink_metadata() {
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err.into()),
        Ok(meta) => {
            ensure!(
                meta.is_file() && meta.len() <= MAX_FILE_BYTES as u64,
                "Expected a small regular file"
            );
            Ok(Some(fs::read(path)?))
        }
    }
}

#[derive(Debug)]
pub(super) struct Declined(pub(super) &'static str);

impl std::fmt::Display for Declined {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.0)
    }
}
impl std::error::Error for Declined {}

pub(super) async fn apply_edit(
    hub: &Hub,
    job: &AgentJob,
    path: &str,
    content: Option<&str>,
) -> Result<()> {
    ensure!(job.can_write, "This agent cannot edit project files");
    let mode = job.permission_mode.context("Missing permission mode")?;
    ensure!(
        matches!(
            mode,
            RoomPermissionMode::Manual | RoomPermissionMode::AcceptEdits | RoomPermissionMode::Auto
        ) && hub.active_permission_mode(job.member_id) == Some(mode),
        {
            hub.log_blocked_action(DenialSource::TurnEnded, "Edit", job.member_id, job.room_id);
            "Inactive review turn"
        }
    );
    if mode == RoomPermissionMode::Auto {
        ensure!(
            content.is_some() && !path.split(['/', '\\']).any(|part| part.starts_with('.')),
            {
                hub.log_blocked_action(
                    DenialSource::WritePolicy,
                    "Edit",
                    job.member_id,
                    job.room_id,
                );
                Declined("Auto requires an ordinary project edit")
            }
        );
    }
    let target = project_file(&job.folder, path)?;
    let original = snapshot(&target)?;
    let action = match content {
        Some(text) => {
            ensure!(text.len() <= MAX_FILE_BYTES, "Edit too large");
            project_text(text.as_bytes())?;
            if let Some(bytes) = &original {
                project_text(bytes)?;
            }
            format!("Write {path}\n{text}")
        }
        None => {
            ensure!(original.is_some(), "Missing file");
            format!("Delete {path}")
        }
    };
    if mode == RoomPermissionMode::Manual {
        ensure!(
            hub.ask_provider_approval(job.member_id, "Edit", &action, None)
                .await?,
            Declined("Edit declined")
        );
    }
    ensure!(
        hub.active_permission_mode(job.member_id) == Some(mode)
            && hub
                .agent_job(job.member_id)?
                .is_some_and(|current| current.can_write && current.folder == job.folder),
        "Write access changed"
    );
    ensure!(
        project_file(&job.folder, path)? == target && snapshot(&target)? == original,
        "File changed during approval"
    );
    if let Some(text) = content {
        if original.is_none() {
            // Only an authorized creation may materialize missing directories.
            ensure!(
                resolve_project_path(&job.folder, path, PathAccess::Create)? == target
                    && snapshot(&target)?.is_none(),
                "Destination changed"
            );
        }
        let mut pending =
            tempfile::NamedTempFile::new_in(target.parent().context("Missing directory")?)?;
        pending.write_all(text.as_bytes())?;
        if original.is_some() {
            pending
                .as_file()
                .set_permissions(target.metadata()?.permissions())?;
            pending.persist(target)?;
        } else {
            pending.persist_noclobber(target)?;
        }
    } else {
        fs::remove_file(target)?;
    }
    Ok(())
}
