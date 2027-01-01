//! Process tree for an agent turn. On Windows each turn runs in a separate Job Object.
//! Dropping [`ProcessTree`] on completion, timeout, cancellation, or Hub shutdown ends
//! the whole tree. If the Hub process dies, Windows closes the job handle and ends
//! the tree. Each process also has a memory limit.
//!
//! On Unix, the process leads its own group. Dropping [`ProcessTree`] kills that group, and while
//! the main process still runs also the descendants that moved to a group of their own, including
//! those whose parent already exited: Linux keeps them below the main process, and macOS records
//! them while it runs. If the Hub process is killed, the tree keeps running.
//!
//! On Linux, the tree also runs in a systemd scope that limits its total memory. All scopes
//! together have a limit too.

use std::{collections::VecDeque, future::Future, process::Output, time::Duration};

use serde::{Deserialize, de::IgnoredAny};
use serde_json::Value;
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWriteExt},
    process::{Child, Command},
};

use super::diagnostics::{ObservedOutput, ProviderProcess};

/// The main process is out and the job is done: wait for the output note to be read as high as this.
const DRAIN_TIMEOUT: Duration = Duration::from_secs(5);

/// How long a stopped turn waits for its main process to exit after the kill.
const EXIT_TIMEOUT: Duration = Duration::from_secs(5);

/// Sets the memory limit in MB, for each process on Windows and for the whole tree on Linux.
/// `off` or `0` removes it.
#[cfg(any(windows, target_os = "linux", test))]
pub(crate) const MEM_LIMIT_ENV: &str = "STRIX_MEM_LIMIT_MB";

/// Default width: wide for CLI to run with node, `cargo build`, unclogged linker,
/// It's just blocking the abnormal process.
#[cfg(any(windows, target_os = "linux", test))]
pub(crate) const DEFAULT_MEM_LIMIT_MB: u64 = 8 * 1024;

/// Read the value of [`MEM_LIMIT_ENV`]; `None` is not a placement.
#[cfg(any(windows, target_os = "linux", test))]
fn parse_mem_limit(value: Option<&str>) -> Option<u64> {
    let v = value.map(str::trim).unwrap_or("");
    if v.is_empty() {
        return Some(DEFAULT_MEM_LIMIT_MB);
    }
    if v.eq_ignore_ascii_case("off") {
        return None;
    }
    match v.parse::<u64>() {
        Ok(0) => None,
        Ok(mb) => Some(mb),
        Err(_) => {
            tracing::warn!(
                "{MEM_LIMIT_ENV}={v} is not a number of MB. Using the default {DEFAULT_MEM_LIMIT_MB}"
            );
            Some(DEFAULT_MEM_LIMIT_MB)
        }
    }
}

/// Hold the tree of one turn; drop this value is shutting down all other processes.
pub struct ProcessTree {
    #[cfg(windows)]
    job: Option<win::Job>,
    #[cfg(unix)]
    _group: ProcessGroup,
    #[cfg(target_os = "linux")]
    scope: Option<scope::Scope>,
}

impl ProcessTree {
    /// There's a job to keep the tree: if you drop this value, the remaining process will definitely be shut down.
    fn has_job(&self) -> bool {
        #[cfg(windows)]
        return self.job.is_some();
        #[cfg(not(windows))]
        true
    }

    /// Explanation if in the tree there is a process that is refused to provide additional memory because
    /// touch the ceiling.
    pub(crate) fn memory_limit_note(&mut self) -> Option<String> {
        #[cfg(windows)]
        if let Some(job) = &self.job
            && job.hit_memory_limit()
        {
            return Some(format!(
                "A process in this turn reached the {} MB memory limit. Set {MEM_LIMIT_ENV} to change the limit or `off` to disable it",
                job.limit_mb.unwrap_or_default()
            ));
        }
        #[cfg(target_os = "linux")]
        if let Some(scope) = &self.scope
            && let Some(kill) = scope.memory_kill()
        {
            return Some(match kill {
                scope::MemoryKill::Tree => format!(
                    "This turn reached the {} MB memory limit and a process was killed. Set {MEM_LIMIT_ENV} to change the limit or `off` to disable it",
                    scope.limit_mb
                ),
                scope::MemoryKill::Shared => "A process in this turn was killed because all agents together reached their memory limit or the machine ran out of memory. Run fewer agents at once".to_owned(),
            });
        }
        None
    }

    /// Explanation for a main process that someone other than Strix killed. Its scope may already
    /// be gone, so the memory limit is only a likely cause.
    fn killed_note(&self, status: std::process::ExitStatus) -> Option<String> {
        #[cfg(target_os = "linux")]
        if let Some(scope) = &self.scope
            && std::os::unix::process::ExitStatusExt::signal(&status) == Some(libc::SIGKILL)
        {
            return Some(format!(
                "The process was killed, possibly for reaching its {} MB memory limit or the limit for all agents together. Set {MEM_LIMIT_ENV} to change the limit or `off` to disable it",
                scope.limit_mb
            ));
        }
        #[cfg(not(target_os = "linux"))]
        // rules-check: allow rust-7-discarded-result only Linux reads the status
        let _ = status;
        None
    }
}

/// Open the process of a turn. On this Windows function, always set the progress flag
/// If you don't create or assign jobs, log and still run.
pub fn spawn(cmd: &mut Command) -> std::io::Result<(Child, ProcessTree)> {
    #[cfg(windows)]
    {
        let limit = parse_mem_limit(std::env::var(MEM_LIMIT_ENV).ok().as_deref());
        win::spawn(cmd, limit, false)
    }
    #[cfg(unix)]
    {
        cmd.process_group(0);
        #[cfg(target_os = "linux")]
        adopt_orphans(cmd);
        #[cfg(target_os = "linux")]
        let (child, scope) = match parse_mem_limit(std::env::var(MEM_LIMIT_ENV).ok().as_deref()) {
            Some(tree_mb) => scope::spawn(cmd, &scope::Limits::new(tree_mb))?,
            None => (cmd.spawn()?, None),
        };
        #[cfg(not(target_os = "linux"))]
        let child = cmd.spawn()?;
        let pid = child
            .id()
            .ok_or_else(|| std::io::Error::other("spawned process has no PID"))?;
        let group = ProcessGroup::new(pid as libc::pid_t);
        let tree = ProcessTree {
            _group: group,
            #[cfg(target_os = "linux")]
            scope,
        };
        Ok((child, tree))
    }
}

/// Reviewed commands must stay in a job so cancellation can stop descendants.
#[cfg(windows)]
pub(crate) fn spawn_reviewed(cmd: &mut Command) -> std::io::Result<(Child, ProcessTree)> {
    let limit = parse_mem_limit(std::env::var(MEM_LIMIT_ENV).ok().as_deref());
    win::spawn(cmd, limit, true)
}

/// Make the process adopt the orphans below it, so that [`descendants`] still finds them.
#[cfg(target_os = "linux")]
fn adopt_orphans(cmd: &mut Command) {
    // SAFETY: Between fork and exec the closure only calls `prctl`, which is async-signal-safe.
    unsafe {
        cmd.pre_exec(|| {
            if libc::prctl(libc::PR_SET_CHILD_SUBREAPER, 1 as libc::c_ulong) == -1 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        })
    };
}

/// The group a spawned process leads. Dropping it kills every process left in the group.
#[cfg(unix)]
struct ProcessGroup {
    leader: libc::pid_t,
    #[cfg(target_os = "macos")]
    watch: Option<watch::Watch>,
}

#[cfg(unix)]
impl ProcessGroup {
    fn new(leader: libc::pid_t) -> Self {
        Self {
            leader,
            #[cfg(target_os = "macos")]
            watch: watch::Watch::start(leader)
                .inspect_err(|error| {
                    tracing::warn!(%error, "Could not record the processes of a command");
                })
                .ok(),
        }
    }
}

#[cfg(unix)]
impl Drop for ProcessGroup {
    fn drop(&mut self) {
        // SAFETY: Signal 0 only checks whether the process exists.
        let running = unsafe { libc::kill(self.leader, 0) } == 0;
        // List them first: descendants of a dead parent can no longer be found.
        let below = if running {
            descendants(self.leader)
        } else {
            Vec::new()
        };
        #[cfg(target_os = "macos")]
        let below = {
            let mut below = below;
            if let Some(watch) = self.watch.take() {
                let recorded = watch.finish();
                // A command that exited by itself ends only its own group.
                if running {
                    below.extend(recorded);
                }
            }
            below
        };
        // SAFETY: A negative PID addresses the process group created for this command.
        unsafe { libc::kill(-self.leader, libc::SIGKILL) };
        for pid in below {
            // SAFETY: The process descended from this command a moment ago. When it leads no
            // group, the first call fails without effect.
            unsafe {
                libc::kill(-pid, libc::SIGKILL);
                libc::kill(pid, libc::SIGKILL);
            }
        }
    }
}

/// Every process below `root`. CLIs start shell tools in groups of their own, so the group of
/// `root` alone misses them.
#[cfg(unix)]
fn descendants(root: libc::pid_t) -> Vec<libc::pid_t> {
    let listing = std::process::Command::new("/bin/ps")
        .args(["-A", "-o", "pid=,ppid="])
        .output();
    let listing = match listing {
        Ok(listing) => String::from_utf8_lossy(&listing.stdout).into_owned(),
        Err(error) => {
            tracing::warn!(%error, "Could not list the processes of a stopped command");
            return Vec::new();
        }
    };
    let pairs: Vec<(libc::pid_t, libc::pid_t)> = listing
        .lines()
        .filter_map(|line| {
            let mut ids = line.split_whitespace().map(str::parse);
            Some((ids.next()?.ok()?, ids.next()?.ok()?))
        })
        .collect();
    let mut found = vec![root];
    let mut next = 0;
    while let Some(&parent) = found.get(next) {
        next += 1;
        for &(pid, ppid) in &pairs {
            if ppid == parent && !found.contains(&pid) {
                found.push(pid);
            }
        }
    }
    found.split_off(1)
}

/// Start a reviewed command. Unlike on Windows, `spawn` already gives every guarantee it needs.
#[cfg(unix)]
pub(crate) fn spawn_reviewed(cmd: &mut Command) -> std::io::Result<(Child, ProcessTree)> {
    spawn(cmd)
}

/// Run a reviewed command and return its exit status and output. Stdout and stderr are read while
/// the command runs. When the command exits, its process tree is stopped, so background processes
/// it started do not outlive it. Reading then waits at most [`DRAIN_TIMEOUT`] for the streams to
/// close, and a stream that stays open is reported in the result instead of blocking the caller.
/// Dropping the returned future also stops the tree.
pub(crate) async fn capture_reviewed(command: &mut Command) -> anyhow::Result<String> {
    use anyhow::Context;

    let (mut child, tree) = spawn_reviewed(command)?;
    let stdout = child.stdout.take().context("Missing command stdout")?;
    let stderr = child.stderr.take().context("Missing command stderr")?;
    let mut streams =
        std::pin::pin!(async { tokio::try_join!(command_output(stdout), command_output(stderr)) });
    let mut read = None;
    let status = loop {
        tokio::select! {
            status = child.wait() => break status.context("Waiting for reviewed command")?,
            result = &mut streams, if read.is_none() => read = Some(result?),
        }
    };
    // Ends the process group or Windows job, which closes the pipes of any background process.
    drop(tree);
    let read = match read {
        Some(read) => Some(read),
        None => tokio::time::timeout(DRAIN_TIMEOUT, streams)
            .await
            .ok()
            .transpose()?,
    };
    Ok(match read {
        Some((stdout, stderr)) => format!("{status}\n{stdout}{stderr}"),
        None => format!("{status}\n[output streams stayed open after the command exited]\n"),
    })
}

const MAX_STREAM_BYTES: usize = 64 * 1024;

async fn command_output(mut stream: impl AsyncRead + Unpin) -> anyhow::Result<String> {
    let mut bytes = Vec::new();
    (&mut stream)
        .take(MAX_STREAM_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .await?;
    if bytes.len() > MAX_STREAM_BYTES {
        // Keep draining so a full pipe cannot block the child.
        tokio::io::copy(&mut stream, &mut tokio::io::sink()).await?;
        bytes.truncate(MAX_STREAM_BYTES);
        bytes.extend_from_slice(b"\n[truncated]\n");
    }
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

#[cfg(test)]
#[tokio::test]
async fn command_output_marks_only_excess_bytes_and_drains_the_stream() {
    let bytes = vec![b'x'; MAX_STREAM_BYTES + 10];
    let exact = command_output(&bytes[..MAX_STREAM_BYTES]).await.unwrap();
    assert_eq!(exact.len(), MAX_STREAM_BYTES);
    let mut stream = bytes.as_slice();
    let clipped = command_output(&mut stream).await.unwrap();
    assert_eq!(clipped, format!("{exact}\n[truncated]\n"));
    assert!(stream.is_empty());
}

/// Results are on hold.
pub struct Finished {
    /// `None` is too late.
    pub output: Option<Output>,
    /// Xem [`ProcessTree::memory_limit_note`].
    pub(crate) memory_note: Option<String>,
}

/// Stdout of [`wait_provider_lines`]: the outside lines of `init`/`result` are kept at this size maximum
/// (Two times the old line is left at this level).
const KEEP_OTHER_BYTES: usize = 4 * 1024 * 1024;

#[derive(Debug, PartialEq, Eq)]
enum LineKind {
    /// The event in between: nowhere to read.
    Drop,
    /// `init` or `result`: always hold.
    Pin,
    /// Not the event: error messages, logs, results in the old `json` format.
    Other,
}

/// Just consider the fact that the whole line is an object that starts right at the beginning of the line: the input line is a
/// The JSON portion is multi-line.
fn line_kind(line: &[u8]) -> LineKind {
    #[derive(Deserialize)]
    struct ItemHead {
        r#type: Option<String>,
    }
    #[derive(Deserialize)]
    struct Head {
        r#type: Option<Value>,
        subtype: Option<Value>,
        event: Option<Value>,
        item: Option<ItemHead>,
        conversation_id: Option<IgnoredAny>,
        status: Option<IgnoredAny>,
    }
    if line.first() != Some(&b'{') {
        return LineKind::Other;
    }
    let Ok(head) = serde_json::from_slice::<Head>(line) else {
        return LineKind::Other;
    };
    let is = |v: &Option<Value>, want: &str| v.as_ref().is_some_and(|v| v == want);
    let name = match (&head.event, &head.r#type) {
        (Some(_), _) => &head.event,
        // The envelope is the result of the old `json`-shaped agy.
        (None, Some(_)) if head.conversation_id.is_some() || head.status.is_some() => {
            return if is(&head.r#type, "result") {
                LineKind::Pin
            } else {
                LineKind::Other
            };
        }
        (None, Some(_)) => &head.r#type,
        (None, None) => return LineKind::Other,
    };
    if is(name, "result")
        || is(name, "init")
        || is(&head.subtype, "init")
        || ["thread.started", "turn.completed", "turn.failed", "error"]
            .iter()
            .any(|n| is(name, n))
        || (is(name, "item.completed")
            && head
                .item
                .as_ref()
                .is_some_and(|v| v.r#type.as_deref() == Some("agent_message")))
    {
        LineKind::Pin
    } else {
        LineKind::Drop
    }
}

/// Select the stdout line that is retained so that memory does not slide along the length of the turn.
struct Retain {
    limit: usize,
    /// Has encountered the first common line with the letter (used as an error message, always keep).
    seen_other: bool,
    /// The line can usually be dropped when too bare: (position in `buf`, length), formerly.
    loose: VecDeque<(usize, usize)>,
    loose_bytes: usize,
}

impl Retain {
    fn new(limit: usize) -> Self {
        Self {
            limit,
            seen_other: false,
            loose: VecDeque::new(),
            loose_bytes: 0,
        }
    }

    /// `line` is set to the `at` position of `buf`; `false` is dropped.
    fn keep(&mut self, at: usize, line: &[u8]) -> bool {
        match line_kind(line) {
            LineKind::Drop => return false,
            LineKind::Pin => {}
            LineKind::Other if !self.seen_other && !line.trim_ascii().is_empty() => {
                self.seen_other = true;
            }
            LineKind::Other => {
                self.loose.push_back((at, line.len()));
                self.loose_bytes += line.len();
            }
        }
        true
    }

    /// Twice the ceiling eliminates the oldest regular lines (always leaving the latest lines: results)
    /// form `json` Returns the number of bytes left. `buf`.
    fn compact(&mut self, buf: &mut Vec<u8>) -> usize {
        if self.loose_bytes <= self.limit.saturating_mul(2) || self.loose.len() < 2 {
            return 0;
        }
        let first = self.loose[0].0;
        let (mut write, mut read, mut freed) = (first, first, 0);
        while self.loose.len() > 1 && self.loose_bytes > self.limit {
            let Some((at, len)) = self.loose.pop_front() else {
                break;
            };
            buf.copy_within(read..at, write);
            write += at - read;
            read = at + len;
            freed += len;
            self.loose_bytes -= len;
        }
        buf.copy_within(read.., write);
        buf.truncate(buf.len() - freed);
        // All the other lines are behind the ones that just left.
        for line in &mut self.loose {
            line.0 -= freed;
        }
        freed
    }
}

/// Read all the pipes, tap into `buf` (with `retain` you just keep the lines you select).
/// As long as the part you've read remains. `on_line` (not included) `\n`) ngay khi
/// Read it; the last line without `\n` is delivered when the pipe is closed.
async fn drain(
    pipe: Option<impl AsyncRead + Unpin>,
    buf: &mut Vec<u8>,
    mut retain: Option<Retain>,
    mut on_line: impl FnMut(&[u8]),
) {
    let Some(mut pipe) = pipe else {
        return;
    };
    // The remaining half (also the front of the line reading incorrectly), and the place where `\n` was found.
    let (mut kept, mut scanned) = (buf.len(), buf.len());
    loop {
        buf.reserve(8 * 1024);
        if !matches!(pipe.read_buf(buf).await, Ok(n) if n > 0) {
            break;
        }
        let mut start = kept;
        while let Some(i) = buf[scanned..].iter().position(|b| *b == b'\n') {
            let next = scanned + i + 1;
            on_line(&buf[start..next - 1]);
            if retain
                .as_mut()
                .is_none_or(|r| r.keep(kept, &buf[start..next]))
            {
                buf.copy_within(start..next, kept);
                kept += next - start;
            }
            start = next;
            scanned = next;
        }
        // Fill in the blanks of the left lines, once for all readings.
        buf.drain(kept..start);
        if let Some(r) = &mut retain {
            kept -= r.compact(buf);
            // Returning memory after a very long line.
            if buf.capacity() > 4 * KEEP_OTHER_BYTES && buf.len() < buf.capacity() / 4 {
                buf.shrink_to(buf.len() * 2);
            }
        }
        scanned = buf.len();
    }
    if kept < buf.len() {
        on_line(&buf[kept..]);
        if retain.as_mut().is_some_and(|r| !r.keep(kept, &buf[kept..])) {
            buf.truncate(kept);
        }
    }
}

/// Kill the tree and wait until its main process has exited, for at most [`EXIT_TIMEOUT`], so the
/// next turn does not share the CLI session and the files with it.
pub(super) async fn stop(mut child: Child, tree: ProcessTree) {
    let pid = child.id();
    drop(tree);
    // Without a Windows job, dropping the tree kills nothing.
    if let Err(error) = child.start_kill() {
        tracing::debug!(pid, %error, "Could not signal a stopped process");
    }
    match tokio::time::timeout(EXIT_TIMEOUT, child.wait()).await {
        Ok(Ok(_)) => {}
        Ok(Err(error)) => tracing::warn!(pid, %error, "Could not wait for a stopped process"),
        Err(_) => tracing::warn!(pid, "A stopped process has not exited yet"),
    }
}

/// Enter `input` into the stdin (if any), waiting for the main output process to maximize `timeout`, while
/// It's still reading stdout/stderr so it doesn't slide because the tube's full.
///
/// Don't wait for the tube to close before you figure it out: the succession process can last.
/// There's a job, you turn off the tree as soon as the main process leaves and you read it.
/// No job, wait for the pipeline to close until the end of the turn and use the read part.
/// Too late or leave this future in the middle if `tree` is left behind (needs `kill_on_drop` to
/// The main process also goes off when there's no job.
pub async fn wait(
    child: Child,
    tree: ProcessTree,
    input: Vec<u8>,
    timeout: Duration,
) -> std::io::Result<Finished> {
    wait_with(
        child,
        tree,
        input,
        tokio::time::sleep(timeout),
        None,
        |_| {},
        None,
    )
    .await
}

pub(super) async fn wait_provider_lines(
    child: Child,
    tree: ProcessTree,
    input: Vec<u8>,
    timeout: impl Future<Output = ()>,
    on_line: impl FnMut(&[u8]),
    process: &mut ProviderProcess,
) -> std::io::Result<Finished> {
    let retain = Some(Retain::new(KEEP_OTHER_BYTES));
    wait_with(child, tree, input, timeout, retain, on_line, Some(process)).await
}

async fn wait_with(
    mut child: Child,
    mut tree: ProcessTree,
    input: Vec<u8>,
    timeout: impl Future<Output = ()>,
    retain: Option<Retain>,
    on_line: impl FnMut(&[u8]),
    process: Option<&mut ProviderProcess>,
) -> std::io::Result<Finished> {
    tokio::pin!(timeout);
    let (stdin, stdout, stderr) = (child.stdin.take(), child.stdout.take(), child.stderr.take());
    let pid = process.as_ref().and_then(|process| process.pid);
    let activity = process.as_ref().map(|process| process.output.clone());
    let stall = async {
        if let Some(activity) = &activity {
            activity.warn_if_silent(pid).await;
        }
        std::future::pending::<()>().await;
    };
    tokio::pin!(stall);
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let mut pipes = Box::pin(async {
        let feed = async move {
            // An early process exit can close stdin before the prompt is written.
            if let Some(mut stdin) = stdin
                && let Err(error) = stdin.write_all(&input).await
                && error.kind() != std::io::ErrorKind::BrokenPipe
            {
                tracing::warn!(%error, "Could not write agent process input");
            }
        };
        tokio::join!(
            feed,
            drain(
                stdout.map(|pipe| ObservedOutput::new(pipe, activity.as_ref())),
                &mut out,
                retain,
                on_line
            ),
            drain(
                stderr.map(|pipe| ObservedOutput::new(pipe, activity.as_ref())),
                &mut err,
                None,
                |_| {}
            )
        );
    });
    let mut closed = false;
    let status = loop {
        tokio::select! {
            status = child.wait() => break Some(status),
            _ = &mut pipes, if !closed => closed = true,
            _ = &mut timeout => break None,
            // `stall` ends in `pending()`, so it never completes.
            _ = &mut stall => unreachable!(),
        }
    };
    // Read before you finish your job.
    let memory_note = tree.memory_limit_note();
    let Some(status) = status else {
        if process.is_some() {
            tracing::info!(pid, "Provider process stopped before it exited");
        }
        stop(child, tree).await;
        return Ok(Finished {
            output: None,
            memory_note,
        });
    };
    let status = status?;
    let memory_note = memory_note.or_else(|| tree.killed_note(status));
    if let Some(process) = process {
        process.exited(status);
    }
    let has_job = tree.has_job();
    // Ends leftover children, which also closes the pipes they hold.
    drop(tree);
    if !closed {
        if has_job {
            // Bound the final drain after the process has already exited.
            let _ = tokio::time::timeout(DRAIN_TIMEOUT, &mut pipes).await;
        } else {
            tokio::select! {
                _ = &mut pipes => {}
                _ = &mut timeout => {}
            }
        }
    }
    drop(pipes);
    Ok(Finished {
        output: Some(Output {
            status,
            stdout: out,
            stderr: err,
        }),
        memory_note,
    })
}

#[cfg(target_os = "linux")]
mod scope;
#[cfg(target_os = "macos")]
mod watch;
#[cfg(windows)]
mod win;

#[cfg(test)]
mod tests;
