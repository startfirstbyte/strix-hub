//! Runs a reviewed PowerShell script on Windows.
use anyhow::Result;
use std::path::{Path, PathBuf};

pub(crate) async fn execute_powershell(
    powershell: &Path,
    folder: &Path,
    script: &str,
) -> Result<String> {
    use base64::{Engine, engine::general_purpose::STANDARD};

    // PowerShell decodes the reviewed text without a second command-line quoting pass.
    let encoded = STANDARD.encode(
        script
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect::<Vec<_>>(),
    );
    let mut command = crate::agents::command(powershell);
    command
        .args(["-NoProfile", "-NonInteractive", "-EncodedCommand", &encoded])
        .current_dir(folder)
        .env_remove("GEMINI_API_KEY")
        .stdin(std::process::Stdio::null());
    crate::agents::proctree::capture_reviewed(&mut command).await
}

pub(crate) fn powershell_path() -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|dir| dir.join("pwsh.exe"))
        .find(|candidate| candidate.is_file())
        .and_then(|candidate| candidate.canonicalize().ok())
}
