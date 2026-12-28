use super::{Launch, Owner, Status};
use crate::agents::{command, proctree};
use anyhow::{Result, anyhow, bail};
use std::{
    env,
    path::{Path, PathBuf},
    sync::Arc,
};
use tokio::{
    io::{AsyncRead, AsyncReadExt},
    time::timeout_at,
};

const STDERR_LIMIT: usize = 16 * 1024;

fn prepare(launch: &Launch, cwd: &Path) -> Result<tokio::process::Command> {
    let mut paths: Vec<_> = env::var_os("PATH")
        .map(|path| {
            env::split_paths(&path)
                .filter(|p| p.is_absolute())
                .collect()
        })
        .unwrap_or_default();
    if let Some(home) = dirs::home_dir() {
        paths.extend([home.join(".local/bin"), home.join(".cargo/bin")]);
    }
    #[cfg(unix)]
    paths.extend([
        PathBuf::from("/opt/homebrew/bin"),
        PathBuf::from("/usr/local/bin"),
        PathBuf::from("/usr/bin"),
        PathBuf::from("/bin"),
    ]);
    let program = Path::new(&launch.server.command);
    let path = if program.components().count() > 1 {
        cwd.join(program)
    } else {
        paths
            .iter()
            .find_map(|dir| {
                let file = dir.join(program);
                #[cfg(windows)]
                for ext in ["exe", "cmd", "bat"] {
                    if file.extension().is_none() && file.with_extension(ext).is_file() {
                        return Some(file.with_extension(ext));
                    }
                }
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    if !file
                        .metadata()
                        .is_ok_and(|m| m.permissions().mode() & 0o111 != 0)
                    {
                        return None;
                    }
                }
                file.is_file().then_some(file)
            })
            .ok_or_else(|| anyhow!("MCP command not found on PATH"))?
    };
    let mut cmd = command(&path);
    cmd.current_dir(cwd).args(&launch.server.args);
    for (name, _) in env::vars_os() {
        if name
            .to_string_lossy()
            .to_ascii_uppercase()
            .starts_with("STRIX_")
        {
            cmd.env_remove(name);
        }
    }
    cmd.env(
        "PATH",
        env::join_paths(paths).map_err(|_| anyhow!("Invalid MCP search path"))?,
    )
    .envs(&launch.env);
    Ok(cmd)
}

impl Owner {
    pub(super) async fn run(mut self, launch: Launch, cwd: PathBuf) {
        let server = launch.server.id;
        tracing::info!(server, "Starting local MCP server");

        let result = self.serve(launch, cwd).await;
        #[cfg(test)]
        if let Some(hub) = self.hub.upgrade() {
            hub.mcp_clients.wait_for_teardown(server).await;
        }
        self.inbox.close();
        self.state.send_replace(match result {
            Ok(()) => {
                tracing::info!(server, "Stopped local MCP server");
                Status::Stopped
            }
            Err(error) => {
                let kind = if *self.state.borrow() == Status::Starting {
                    "startup"
                } else {
                    "connection"
                };
                tracing::warn!(server, kind, "Local MCP server failed");
                Status::Failed(error.to_string())
            }
        });
    }
    async fn serve(&mut self, launch: Launch, cwd: PathBuf) -> Result<()> {
        let id = launch.server.id;
        let revision = launch.server.revision;
        let lookup = tokio::task::spawn_blocking(move || {
            let cmd = prepare(&launch, &cwd)?;
            // One byte threshold for both the stderr stream and protocol values.
            let mut secrets: Vec<_> = launch.env.into_values().filter(|s| s.len() >= 8).collect();
            secrets.sort_by_key(|s| std::cmp::Reverse(s.len()));
            Ok::<_, anyhow::Error>((cmd, Arc::new(secrets)))
        });
        let (mut cmd, secrets) = tokio::select! {
            biased;
            _ = self.stop.cancelled() => return Ok(()),
            result = timeout_at(self.deadline, lookup) => result
                .map_err(|_| anyhow!("MCP command lookup timed out"))?
                .map_err(|_| anyhow!("MCP command lookup failed"))??,
        };
        // On Windows require job assignment. On Unix spawn_reviewed delegates to spawn.
        let (mut child, tree) = proctree::spawn_reviewed(&mut cmd)
            .map_err(|e| anyhow!("Cannot start MCP server ({})", e.kind()))?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| anyhow!("Missing MCP stdin"))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| anyhow!("Missing MCP stdout"))?;
        let stderr = child
            .stderr
            .take()
            .ok_or_else(|| anyhow!("Missing MCP stderr"))?;
        let mut tail = Vec::new();
        let mut diagnostics = Box::pin(read_tail(stderr, &mut tail, &secrets));
        let stop = self.stop.clone();
        let mut session = Box::pin(self.session(id, revision, (stdout, stdin), secrets.clone()));
        let mut drained = false;
        let outcome = loop {
            tokio::select! {
                biased;
                _ = stop.cancelled() => break Ok(()),
                _ = child.wait() => break Err(anyhow!("MCP server exited")),
                _ = &mut diagnostics, if !drained => drained = true,
                result = &mut session => break result,
            }
        };
        drop(session);
        self.inbox.close();
        if *self.state.borrow() == Status::Connected && !stop.is_cancelled() {
            // Only requests still in the queue are known never to have run.
            while let Ok(request) = self.inbox.try_recv() {
                drop(request.reply.send(super::Response::Unsent(request.tool)));
            }
        }
        // Unix process tree teardown runs ps. Reap different servers concurrently.
        tokio::task::spawn_blocking(move || drop(tree))
            .await
            .map_err(|_| anyhow!("MCP process cleanup failed"))?;
        child
            .wait()
            .await
            .map_err(|_| anyhow!("Cannot reap MCP process"))?;
        if outcome.is_err()
            && !drained
            && tokio::time::timeout(std::time::Duration::from_millis(100), &mut diagnostics)
                .await
                .is_err()
        {
            tracing::debug!(server = id, "MCP stderr pipe remained open");
        }
        drop(diagnostics);
        if let Err(error) = &outcome
            && !tail.is_empty()
        {
            bail!("{error}: {}", String::from_utf8_lossy(&tail))
        }
        outcome
    }
}

// Keep a possible split secret only in the input buffer, never in the diagnostic tail.
async fn read_tail(mut stream: impl AsyncRead + Unpin, tail: &mut Vec<u8>, secrets: &[String]) {
    let mut input = Vec::new();
    let mut chunk = [0; 8192];
    let overlap = secrets.first().map_or(0, |s| s.len() - 1);
    loop {
        let n = stream.read(&mut chunk).await.unwrap_or_default();
        input.extend_from_slice(&chunk[..n]);
        let end = if n == 0 {
            input.len()
        } else {
            input.len().saturating_sub(overlap)
        };
        let mut pos = 0;
        while pos < end {
            if let Some(secret) = secrets
                .iter()
                .find(|s| input[pos..].starts_with(s.as_bytes()))
            {
                tail.extend_from_slice(b"[redacted]");
                pos += secret.len();
            } else {
                tail.push(input[pos]);
                pos += 1;
            }
        }
        input.drain(..pos);
        tail.drain(..tail.len().saturating_sub(STDERR_LIMIT));
        if n == 0 {
            return;
        }
    }
}
