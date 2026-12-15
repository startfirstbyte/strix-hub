use super::providers::{antigravity, codex};
use super::{Provider, auth_status, default_models, find_cli};
use serde::Serialize;
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};

/// Provider's CLI command and its version.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CliInfo {
    pub provider: Provider,
    pub path: Option<String>,
    pub version: Option<String>,
    pub models: Vec<String>,
    /// Logged in yet; `None` when CLI does not indicate status.
    pub logged_in: Option<bool>,
    /// The limit of the registration session (ISO 8601) if specified by the CLI.
    pub login_expires_at: Option<String>,
}

/// Login status read from `claude auth status --json`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthStatus {
    pub logged_in: bool,
    pub expires_at: Option<String>,
}

/// `loggedIn` and `loginExpiresAt` are from `claude auth status --json`'s JSON.
/// Do not read other schools (email...) so as not to keep personal information.
pub fn parse_claude_auth_status(out: &[u8]) -> Option<AuthStatus> {
    let v: Value = serde_json::from_slice(out).ok()?;
    let logged_in = v.get("loggedIn")?.as_bool()?;
    let expires_at = v
        .get("loginExpiresAt")
        .and_then(Value::as_str)
        .map(String::from);
    Some(AuthStatus {
        logged_in,
        expires_at,
    })
}

/// Running `claude auth status --json` (consolidated, time-limited).
/// Normal flow (for PTY logins) and `spawn_blocking`. Error or odd JSON is `None`.
pub fn claude_auth_status_blocking(program: &Path, timeout: Duration) -> Option<AuthStatus> {
    let launch = crate::cli_shim::resolve(program);
    let mut cmd = std::process::Command::new(&launch.program);
    cmd.args(&launch.prefix)
        .args(["auth", "status", "--json"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    let mut child = cmd.spawn().ok()?;
    let mut stdout = child.stdout.take()?;
    // Read the stdout in private stream so that the CLI is
    // not blocked when the output is larger than the pipe buffer.
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Err(error) = std::io::Read::read_to_end(&mut stdout, &mut buf) {
            tracing::warn!(target: super::LOG_TARGET, %error, "Could not read Claude authentication status");
        }
        // The receiver can already have returned after a timeout.
        let _ = tx.send(buf);
    });
    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(50));
            }
            _ => {
                if let Err(error) = child.kill() {
                    tracing::warn!(target: super::LOG_TARGET, %error, "Could not kill Claude authentication status process");
                }
                if let Err(error) = child.wait() {
                    tracing::warn!(target: super::LOG_TARGET, %error, "Could not reap Claude authentication status process");
                }
                return None;
            }
        }
    }
    // When not logged in `claude auth status` can extract another code 0 but still print JSON.
    let left = deadline
        .saturating_duration_since(Instant::now())
        .max(Duration::from_millis(500));
    parse_claude_auth_status(&rx.recv_timeout(left).ok()?)
}

/// Claude Code's login status (no cache), running on the blocking stream.
pub async fn claude_auth(program: Option<PathBuf>) -> Option<AuthStatus> {
    let prog = program?;
    tokio::task::spawn_blocking(move || claude_auth_status_blocking(&prog, Duration::from_secs(20)))
        .await
        .ok()
        .flatten()
}

/// Find the Antigravity CLI `agy` (see `antigravity::find_cli`).
pub fn find_agy() -> Option<PathBuf> {
    antigravity::find_cli()
}

/// Model name from `agy models`: the initials of each line look like a slug.
pub fn parse_model_list(out: &str) -> Vec<String> {
    let bullet = |c: char| matches!(c, '*' | '-' | '•' | '`' | '>');
    let mut v: Vec<String> = out
        .lines()
        .filter_map(|l| {
            l.split_whitespace()
                .map(|w| w.trim_matches(bullet))
                .find(|w| !w.is_empty())
        })
        .filter(|w| {
            w.len() > 2
                && w.chars().next().is_some_and(|c| c.is_ascii_lowercase())
                && w.chars().any(|c| c == '-' || c.is_ascii_digit())
                && w.chars().all(|c| {
                    c.is_ascii_lowercase()
                        || c.is_ascii_digit()
                        || matches!(c, '-' | '.' | '_' | '/')
                })
        })
        .map(String::from)
        .collect();
    v.dedup();
    v
}

/// The Antigravity log status is derived from the `agy models` run result.
/// - Successful with the non-empty model list => logged in (`true`).
/// - Failure to include the login request notification => Not logged in (`false`).
/// - Other error (network, timeout...) => `None` to not log in.
pub fn parse_agy_models_auth(
    success: bool,
    stdout: &[u8],
    stderr: &[u8],
    models: &[String],
) -> Option<AuthStatus> {
    if success && !models.is_empty() {
        return Some(AuthStatus {
            logged_in: true,
            expires_at: None,
        });
    }
    let combined = format!(
        "{}\n{}",
        String::from_utf8_lossy(stdout),
        String::from_utf8_lossy(stderr)
    )
    .to_ascii_lowercase();
    let signed_out = [
        "please sign in",
        "not signed in",
        "not logged in",
        "unauthenticated",
        "authentication required",
    ];
    if signed_out.iter().any(|m| combined.contains(m)) {
        return Some(AuthStatus {
            logged_in: false,
            expires_at: None,
        });
    }
    None
}

pub(crate) fn command(program: &Path) -> tokio::process::Command {
    let launch = crate::cli_shim::resolve(program);
    let mut cmd = tokio::process::Command::new(&launch.program);
    cmd.args(&launch.prefix)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    #[cfg(windows)]
    cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    cmd
}

/// CLI results from the supplier.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CliProbe {
    /// No execution file found (`path` is `None`).
    NotFound(CliInfo),
    /// Found `path` but running `--version` failed, expired, or empty output.
    Failed(CliInfo),
    /// Find `path` and read the valid (not empty) version.
    Ready(CliInfo),
}

impl CliProbe {
    pub fn info(&self) -> &CliInfo {
        match self {
            Self::NotFound(info) | Self::Failed(info) | Self::Ready(info) => info,
        }
    }

    pub fn into_info(self) -> CliInfo {
        match self {
            Self::NotFound(info) | Self::Failed(info) | Self::Ready(info) => info,
        }
    }
}

pub(super) fn parse_cli_version(stdout: &[u8]) -> Option<String> {
    String::from_utf8_lossy(stdout)
        .lines()
        .next()
        .map(|l| l.trim().to_string())
        .filter(|s| !s.is_empty())
}

/// Search for CLI at `path` has been found (or `None` if not installed).
pub async fn probe_cli_at(p: Provider, path: Option<PathBuf>) -> CliProbe {
    let mut models: Vec<String> = default_models(p).into_iter().map(String::from).collect();
    let Some(prog) = path else {
        return CliProbe::NotFound(CliInfo {
            provider: p,
            path: None,
            version: None,
            models,
            logged_in: None,
            login_expires_at: None,
        });
    };
    let mut version = None;
    let mut agy_auth = None;
    // Login status: Claude runs in parallel with `--version` , Antigravity
    // decreases from `agy models` , Codex reads after `--version` .
    let claude_auth_task = (p == Provider::Claude).then(|| {
        let prog = prog.clone();
        tokio::spawn(async move { auth_status(p, &prog).await })
    });
    let mut cmd = command(&prog);
    cmd.arg("--version").stdin(Stdio::null());
    if let Ok(Ok(out)) = tokio::time::timeout(Duration::from_secs(20), cmd.output()).await
        && out.status.success()
    {
        version = parse_cli_version(&out.stdout);
    }
    // Antigravity CLI lists the model of the account: `agy models` (just ask when the CLI is running).
    if p == Provider::Antigravity && version.is_some() {
        let mut cmd = command(&prog);
        cmd.arg("models").stdin(Stdio::null());
        if let Ok(Ok(out)) = tokio::time::timeout(Duration::from_secs(30), cmd.output()).await {
            let list = if out.status.success() {
                parse_model_list(&String::from_utf8_lossy(&out.stdout))
            } else {
                Vec::new()
            };
            agy_auth = parse_agy_models_auth(out.status.success(), &out.stdout, &out.stderr, &list);
            if !list.is_empty() {
                models = list;
            }
        }
    }
    let auth = match p {
        Provider::Claude => match claude_auth_task {
            Some(task) => task.await.ok().flatten(),
            None => None,
        },
        Provider::Antigravity => agy_auth,
        Provider::Codex => {
            models.extend(codex::cached_models().await);
            auth_status(p, &prog).await
        }
    };
    let info = CliInfo {
        provider: p,
        path: Some(prog.display().to_string()),
        version,
        models,
        logged_in: auth.as_ref().map(|a| a.logged_in),
        login_expires_at: auth.and_then(|a| a.expires_at),
    };
    if info.version.is_some() {
        CliProbe::Ready(info)
    } else {
        CliProbe::Failed(info)
    }
}

/// Search for the CLI version (`--version`) and sort the `NotFound` / `Failed` / `Ready` state.
pub async fn probe_cli(p: Provider) -> CliProbe {
    probe_cli_at(p, find_cli(p)).await
}

/// Read the CLI version (`--version`), to the Connections screen and the button to refresh the model.
pub async fn cli_info(p: Provider) -> CliInfo {
    probe_cli(p).await.into_info()
}
