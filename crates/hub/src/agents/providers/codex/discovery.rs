use super::*;

pub(crate) fn find_cli() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("STRIX_CODEX_CMD") {
        return Some(p.into());
    }
    let paths: Vec<PathBuf> = std::env::var_os("PATH")
        .map(|p| std::env::split_paths(&p).collect())
        .unwrap_or_default();
    let releases = dirs::home_dir().map(|h| h.join(".codex/packages/standalone/releases"));
    find_installed_cli(dirs::data_local_dir(), releases, paths)
}

/// Order: Codex Desktop bin, then the newest standalone release, then npm / PATH / `~/.local/bin`.
/// The desktop bin is a junction chain that may not resolve from a `is_file` check, so the
/// newest release is the fallback. Without it, an older npm shim (e.g. 0.175) would be used.
/// An npm install on PATH still wins when its `package.json` version is newer than that release.
pub(super) fn find_installed_cli(
    local_data: Option<PathBuf>,
    releases: Option<PathBuf>,
    mut paths: Vec<PathBuf>,
) -> Option<PathBuf> {
    let names: &[&str] = if cfg!(windows) {
        &["codex.exe", "codex.cmd"]
    } else {
        &["codex"]
    };
    let desktop = local_data.map(|root| root.join("Programs/OpenAI/Codex/bin"));
    if let Some(p) = dirs::data_dir() {
        paths.push(p.join("npm"));
    }
    if let Some(p) = dirs::home_dir() {
        paths.push(p.join(".local/bin"));
    }
    if !cfg!(windows) {
        // Off Windows keep the previous order: PATH first, then the desktop bin.
        return paths
            .iter()
            .find_map(|p| first_file(p, names))
            .or_else(|| desktop.as_ref().and_then(|d| first_file(d, names)));
    }
    // Windows: an npm shim can precede the Desktop install on PATH, so Desktop comes first.
    if let Some(p) = desktop.as_ref().and_then(|d| first_file(d, names)) {
        return Some(p);
    }
    let standalone = releases.as_deref().and_then(newest_release_cli);
    let on_path = paths.iter().find_map(|p| first_file(p, names));
    match (standalone, on_path) {
        // A PATH CLI wins only when its npm version is known and newer than the standalone one,
        // so a leftover old standalone release cannot shadow a newer npm install.
        (Some((sv, sp)), Some(pp)) => match npm_cli_version(&pp) {
            Some(pv) if pv > sv => Some(pp),
            _ => Some(sp),
        },
        (Some((_, sp)), None) => Some(sp),
        (None, pp) => pp,
    }
}

/// Stable numeric version (`0.177.3`); pre-release text such as `0.180.0-alpha.1` yields `None`.
pub(super) fn parse_version(text: &str) -> Option<Vec<u64>> {
    text.trim()
        .split('.')
        .map(|p| p.parse::<u64>().ok())
        .collect()
}

/// Version of an npm-installed shim, read from `node_modules/@openai/codex/package.json`
/// next to it. `None` when the CLI is not an npm install or the version is not stable.
pub(super) fn npm_cli_version(cli: &Path) -> Option<Vec<u64>> {
    let manifest = cli
        .parent()?
        .join("node_modules/@openai/codex/package.json");
    let v: Value = serde_json::from_slice(&std::fs::read(manifest).ok()?).ok()?;
    parse_version(v.get("version")?.as_str()?)
}

pub(super) fn first_file(dir: &Path, names: &[&str]) -> Option<PathBuf> {
    names.iter().map(|n| dir.join(n)).find(|p| p.is_file())
}

/// Release folders are named `<version>-<target>` (e.g. `0.177.3-x86_64-pc-windows-msvc`).
/// Pick the highest version for this machine's architecture that has a binary under `bin/`.
pub(super) fn newest_release_cli(releases: &Path) -> Option<(Vec<u64>, PathBuf)> {
    let name = if cfg!(windows) { "codex.exe" } else { "codex" };
    let arch_prefix = format!("{}-", std::env::consts::ARCH);
    let mut best: Option<(Vec<u64>, PathBuf)> = None;
    for entry in std::fs::read_dir(releases).ok()?.flatten() {
        let dir_name = entry.file_name().to_string_lossy().into_owned();
        // Only stable releases built for this architecture: the suffix after the version must be
        // a target triple for `ARCH` (skips `0.180.0-rc1-<target>` and other architectures).
        let Some((version_text, rest)) = dir_name.split_once('-') else {
            continue;
        };
        if !rest.starts_with(&arch_prefix) {
            continue;
        }
        let Some(version) = parse_version(version_text) else {
            continue;
        };
        let exe = entry.path().join("bin").join(name);
        if exe.is_file() && best.as_ref().is_none_or(|(v, _)| version > *v) {
            best = Some((version, exe));
        }
    }
    best
}
