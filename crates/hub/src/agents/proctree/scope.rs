//! A systemd scope with a memory limit for each process tree on Linux. Without one, the tree
//! shares the cgroup of Strix, and systemd stops all of Strix when the kernel kills a tool that
//! ran out of memory. All scopes share a slice, which limits them together.

use std::{
    io::{self, PipeReader, PipeWriter, Read, Write},
    os::fd::{AsRawFd, RawFd},
    path::{Path, PathBuf},
    thread,
    time::{Duration, Instant},
};

use anyhow::{Context, bail};
use tokio::process::{Child, Command};

const MB: u64 = 1024 * 1024;

/// Swap allowed on top of a memory limit is this fraction of it, 1 GB for a tree by default.
const SWAP_DIVISOR: u64 = 8;

/// Holds the scopes of every Hub of this user. Its name places it below `app.slice`.
const SHARED_SLICE: &str = "app-strix.slice";

/// Part of the physical memory that all trees together may use.
const SHARED_PERCENT: u64 = 75;

/// How long systemd may take to answer, and then to move the process.
const SYSTEMD_TIMEOUT: Duration = Duration::from_secs(2);

/// How long the new process waits for its scope before it runs without one. It outlasts both
/// [`SYSTEMD_TIMEOUT`] waits, so the process does not start while it is being moved.
const START_TIMEOUT_MS: libc::c_int = 5_000;

/// Sent instead of a PID when the process could not be created.
const NO_PROCESS: libc::pid_t = 0;

/// The limit of one tree, and the slice that limits all trees together.
pub(super) struct Limits {
    pub(super) tree_mb: u64,
    slice: String,
    /// `None` when the size of the physical memory is unknown.
    shared_bytes: Option<u64>,
}

impl Limits {
    pub(super) fn new(tree_mb: u64) -> Self {
        Self {
            tree_mb,
            slice: SHARED_SLICE.to_owned(),
            shared_bytes: physical_memory().map(|bytes| bytes / 100 * SHARED_PERCENT),
        }
    }
}

fn physical_memory() -> Option<u64> {
    // SAFETY: `sysconf` only reads system settings and reports a failure as -1.
    let (pages, size) = unsafe {
        (
            libc::sysconf(libc::_SC_PHYS_PAGES),
            libc::sysconf(libc::_SC_PAGESIZE),
        )
    };
    u64::try_from(pages)
        .ok()?
        .checked_mul(u64::try_from(size).ok()?)
}

/// Why the kernel killed a process of a tree.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum MemoryKill {
    /// The tree reached its own limit.
    Tree,
    /// All trees together reached the shared limit, or the machine ran out of memory.
    Shared,
}

pub(super) struct Scope {
    cgroup: PathBuf,
    pub(super) limit_mb: u64,
}

impl Scope {
    /// Whether the kernel killed a process of this tree for memory. It is `None` once the last
    /// process has exited, because systemd then removes the cgroup.
    pub(super) fn memory_kill(&self) -> Option<MemoryKill> {
        let events = std::fs::read_to_string(self.cgroup.join("memory.events")).ok()?;
        memory_kill(&events)
    }
}

/// `oom_kill` counts the killed processes of a cgroup whichever limit was reached. `oom` counts
/// only the times the cgroup reached its own.
fn memory_kill(events: &str) -> Option<MemoryKill> {
    let count = |name: &str| {
        events
            .lines()
            .filter_map(|line| line.split_once(' '))
            .find(|(key, _)| *key == name)
            .and_then(|(_, count)| count.trim().parse::<u64>().ok())
            .unwrap_or(0)
    };
    if count("oom_kill") == 0 {
        return None;
    }
    Some(if count("oom") > 0 {
        MemoryKill::Tree
    } else {
        MemoryKill::Shared
    })
}

/// Start `cmd` in a scope of its own. The process waits between fork and exec until systemd has
/// moved it, so everything it starts is in the scope too. If that fails, log it and run without a
/// limit. `cmd` must not be spawned again.
pub(super) fn spawn(cmd: &mut Command, limits: &Limits) -> io::Result<(Child, Option<Scope>)> {
    let (pid_reader, pid_writer) = io::pipe()?;
    let (ready_reader, ready_writer) = io::pipe()?;
    let mut failed = pid_writer.try_clone()?;
    thread::scope(|threads| {
        let mover = thread::Builder::new()
            .name("strix-scope".into())
            .spawn_scoped(threads, move || {
                move_when_forked(pid_reader, ready_writer, limits)
            })?;
        // SAFETY: Between fork and exec the closure only makes async-signal-safe calls, on pipes
        // it owns.
        unsafe {
            cmd.pre_exec(move || {
                wait_until_moved(pid_writer.as_raw_fd(), ready_reader.as_raw_fd());
                Ok(())
            })
        };
        let child = cmd.spawn();
        if child.is_err() {
            // Without a fork nobody else wakes the thread. If only exec failed, the thread has its
            // PID and may have closed the pipe, so an error here means there is nobody to wake.
            // rules-check: allow rust-7-discarded-result an error means the thread already has its PID
            let _ = failed.write_all(&NO_PROCESS.to_ne_bytes());
        }
        let scope = mover
            .join()
            .map_err(|_| io::Error::other("The thread that limits memory panicked"))?;
        Ok((child?, scope))
    })
}

/// Runs in the new process. A failure only means that it starts without waiting.
fn wait_until_moved(pid_writer: RawFd, ready: RawFd) {
    // SAFETY: Both descriptors are open, and the pointers are to live locals of the given size.
    unsafe {
        let pid = libc::getpid();
        if libc::write(pid_writer, (&raw const pid).cast(), size_of_val(&pid)) == -1 {
            return;
        }
        let mut ready = libc::pollfd {
            fd: ready,
            events: libc::POLLIN,
            revents: 0,
        };
        libc::poll(&raw mut ready, 1, START_TIMEOUT_MS);
    }
}

fn move_when_forked(
    mut pid_reader: PipeReader,
    mut ready: PipeWriter,
    limits: &Limits,
) -> Option<Scope> {
    let mut pid = NO_PROCESS.to_ne_bytes();
    let pid = match pid_reader.read_exact(&mut pid) {
        Ok(()) => libc::pid_t::from_ne_bytes(pid),
        Err(_) => NO_PROCESS,
    };
    if pid == NO_PROCESS {
        return None;
    }
    let scope = create(pid, limits)
        .inspect_err(|error| {
            tracing::warn!(
                pid,
                "Could not limit the memory of a process. Running without a limit: {error:#}"
            );
        })
        .ok();
    if let Err(error) = ready.write_all(&[1]) {
        tracing::warn!(pid, %error, "Could not release a process after limiting its memory");
    }
    scope
}

/// Call a method of the user's systemd manager.
fn call_systemd(
    method: &str,
    arguments: impl FnOnce(&mut std::process::Command),
) -> anyhow::Result<()> {
    let mut command = std::process::Command::new("busctl");
    command
        .arg("--user")
        .arg(format!("--timeout={}", SYSTEMD_TIMEOUT.as_secs()))
        .args(["call", "org.freedesktop.systemd1"])
        .args([
            "/org/freedesktop/systemd1",
            "org.freedesktop.systemd1.Manager",
        ])
        .arg(method);
    arguments(&mut command);
    let output = command.output().context("Could not run busctl")?;
    if !output.status.success() {
        let error = String::from_utf8_lossy(&output.stderr);
        bail!("systemd refused {method}: {}", error.trim());
    }
    Ok(())
}

/// The D-Bus arguments of two unit properties that limit memory and swap.
fn memory_properties(command: &mut std::process::Command, bytes: u64) {
    command.args(["MemoryMax", "t", &bytes.to_string()]).args([
        "MemorySwapMax",
        "t",
        &(bytes / SWAP_DIVISOR).to_string(),
    ]);
}

/// Limit all scopes in the slice together. systemd keeps the setting until the user logs out, also
/// while the slice is empty, and setting it again changes nothing.
fn limit_slice(slice: &str, bytes: u64) -> anyhow::Result<()> {
    call_systemd("SetUnitProperties", |command| {
        command.args(["sba(sv)", slice, "true", "2"]);
        memory_properties(command, bytes);
    })
}

/// Ask the user's systemd for a scope that holds `pid`, and wait until the process is in it.
fn create(pid: libc::pid_t, limits: &Limits) -> anyhow::Result<Scope> {
    if let Some(bytes) = limits.shared_bytes
        && let Err(error) = limit_slice(&limits.slice, bytes)
    {
        // The limit of the tree still applies.
        tracing::warn!("Could not limit the memory of all agents together: {error:#}");
    }
    let unit = format!("strix-{pid}.scope");
    call_systemd("StartTransientUnit", |command| {
        command
            .args(["ssa(sv)a(sa(sv))", &unit, "fail", "6"])
            .args(["PIDs", "au", "1", &pid.to_string()])
            .args(["Slice", "s", &limits.slice]);
        memory_properties(command, limits.tree_mb.saturating_mul(MB));
        command
            // Keep the provider running when the kernel kills one of its tools.
            .args(["OOMPolicy", "s", "continue"])
            .args(["CollectMode", "s", "inactive-or-failed"])
            .arg("0");
    })?;
    let cgroup = wait_for_cgroup(pid, &unit)?;
    if !cgroup.join("memory.events").exists() {
        bail!("The memory controller is not available to user services");
    }
    Ok(Scope {
        cgroup,
        limit_mb: limits.tree_mb,
    })
}

fn wait_for_cgroup(pid: libc::pid_t, unit: &str) -> anyhow::Result<PathBuf> {
    let deadline = Instant::now() + SYSTEMD_TIMEOUT;
    loop {
        let cgroups = std::fs::read_to_string(format!("/proc/{pid}/cgroup"))
            .context("Could not read the cgroup of the process")?;
        // cgroup v2 has one line, `0::/path`.
        let path = cgroups.lines().find_map(|line| line.strip_prefix("0::/"));
        if let Some(path) = path.filter(|path| path.ends_with(unit)) {
            return Ok(Path::new("/sys/fs/cgroup").join(path));
        }
        if Instant::now() >= deadline {
            bail!("systemd did not move the process in time");
        }
        thread::sleep(Duration::from_millis(2));
    }
}

#[cfg(test)]
mod tests;
