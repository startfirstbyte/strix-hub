//! Reference documents a proposal reads from the room's project folder.
//!
//! An agent names project-relative paths. The Hub reads the files itself, so a proposal never
//! carries text the agent typed in as a document, and it can never reach a file outside the folder.

use std::path::Path;

use super::SkillDocumentInput;
use super::documents::{DOCUMENT_MAX_BYTES, DOCUMENT_NAME_MAX_CHARS, size_label};
use crate::permissions::one_line;
use crate::rooms::files::project_files::{resolve, sensitive};

/// Read each path under `root`, which must be canonical, into a document named after the file.
///
/// Returns a message for every path that cannot be attached. The content checks that apply to every
/// skill document, such as the supported types and the total size, run later in `check_draft`.
pub(super) fn read(
    root: &Path,
    paths: &[String],
) -> std::result::Result<Vec<SkillDocumentInput>, Vec<String>> {
    let mut documents = Vec::new();
    let mut problems = Vec::new();
    for path in paths {
        match read_one(root, path.trim()) {
            Ok(document) => documents.push(document),
            Err(problem) => problems.push(problem),
        }
    }
    if problems.is_empty() {
        Ok(documents)
    } else {
        Err(problems)
    }
}

fn read_one(root: &Path, path: &str) -> std::result::Result<SkillDocumentInput, String> {
    let shown = one_line(path, DOCUMENT_NAME_MAX_CHARS);
    let full = resolve(root, path).map_err(|error| format!("{shown}: {error}"))?;
    let metadata = std::fs::metadata(&full).map_err(|_| format!("{shown} could not be read."))?;
    if !metadata.is_file() {
        return Err(format!("{shown} is not a file."));
    }
    let name = path.rsplit('/').next().unwrap_or(path);
    let canonical_name = full.file_name().and_then(|name| name.to_str());
    if sensitive(name) || canonical_name.is_some_and(sensitive) {
        return Err(format!(
            "{shown} may hold secrets, so it cannot be attached."
        ));
    }
    let size = usize::try_from(metadata.len()).unwrap_or(usize::MAX);
    if size > DOCUMENT_MAX_BYTES {
        return Err(format!(
            "{shown} is {}. Each document must be {} or smaller.",
            size_label(size),
            size_label(DOCUMENT_MAX_BYTES)
        ));
    }
    let bytes = std::fs::read(&full).map_err(|_| format!("{shown} could not be read."))?;
    let content =
        String::from_utf8(bytes).map_err(|_| format!("{shown} is not a UTF-8 text file."))?;
    Ok(SkillDocumentInput {
        name: name.to_owned(),
        content,
    })
}
