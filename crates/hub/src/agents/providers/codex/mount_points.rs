//! Empty folders that the Linux sandbox of a killed Codex process leaves in the project.
use std::io::ErrorKind;
use std::path::PathBuf;

use crate::agents::{AgentJob, LOG_TARGET, Provider};
use crate::permissions::RoomPermissionMode;

/// Names that Codex protects in a writable folder. Where one is missing, its sandbox creates an
/// empty folder to mount over, and removes it when the command ends.
const PROTECTED: [&str; 4] = [".git", ".agents", ".codex", ".aws"];

/// The protected names that the project did not have before a turn.
pub(in crate::agents) struct MountPoints(Vec<PathBuf>);

impl MountPoints {
    /// Call it before the turn starts. Only a write turn is covered: it holds the writer lock, so
    /// no other turn of Strix can be using a mount point in the project. Full access has no sandbox.
    pub(in crate::agents) fn missing_before(job: &AgentJob) -> Self {
        let sandboxed = cfg!(target_os = "linux")
            && job.provider == Provider::Codex
            && job.can_write
            && job.permission_mode != Some(RoomPermissionMode::FullAccess);
        if !sandboxed {
            return Self(Vec::new());
        }
        Self(
            PROTECTED
                .iter()
                .map(|name| job.folder.join(name))
                // Any other error leaves it unknown whether the folder is the project's own.
                .filter(|path| {
                    path.symlink_metadata()
                        .is_err_and(|error| error.kind() == ErrorKind::NotFound)
                })
                .collect(),
        )
    }

    /// Call it after the process of a turn that did not complete has exited.
    pub(in crate::agents) fn remove_leftovers(self, job: &AgentJob) {
        for path in self.0 {
            // Removes only an empty folder: it fails on one with content, a file or a link.
            match std::fs::remove_dir(&path) {
                Ok(()) => {
                    tracing::info!(target: LOG_TARGET, room = job.room_id, member = job.member_id,
                        folder = ?path.file_name(), "Removed an empty folder of the Codex sandbox");
                }
                Err(error) if error.kind() == ErrorKind::NotFound => {}
                Err(error) => {
                    tracing::debug!(target: LOG_TARGET, room = job.room_id, member = job.member_id,
                        folder = ?path.file_name(), %error, "Kept a folder created during a Codex turn");
                }
            }
        }
    }
}
