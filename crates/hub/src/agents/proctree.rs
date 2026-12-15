//! Process tree for an agent turn. On Windows each turn runs in a separate Job Object.
//! Dropping [`ProcessTree`] on completion, timeout, cancellation, or Hub shutdown ends
//! the whole tree. If the Hub process dies, Windows closes the job handle and ends
//! the tree. Each process also has a memory limit.
//!
//! On other platforms, this behaves like `Command::spawn`.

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

/// Set the memory ceiling for each process, calculated in MB; `off` or `0` is zero.
pub const MEM_LIMIT_ENV: &str = "STRIX_MEM_LIMIT_MB";

/// Default width: wide for CLI to run with node, `cargo build`, unclogged linker,
/// It's just blocking the abnormal process.
pub const DEFAULT_MEM_LIMIT_MB: u64 = 8 * 1024;

/// Read the value of [`MEM_LIMIT_ENV`]; `None` is not a placement.
#[cfg(any(windows, test))]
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
}

impl ProcessTree {
    /// There's a job to keep the tree: if you drop this value, the remaining process will definitely be shut down.
    fn has_job(&self) -> bool {
        #[cfg(windows)]
        return self.job.is_some();
        #[cfg(not(windows))]
        false
    }

    /// Explanation if in the tree there is a process that is refused to provide additional memory because
    /// touch the ceiling.
    pub fn memory_limit_note(&mut self) -> Option<String> {
        #[cfg(windows)]
        if let Some(job) = &self.job
            && job.hit_memory_limit()
        {
            return Some(format!(
                "A process in this turn reached the {} MB memory limit. Set {MEM_LIMIT_ENV} to change the limit or `off` to disable it",
                job.limit_mb.unwrap_or_default()
            ));
        }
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
    #[cfg(not(windows))]
    {
        Ok((cmd.spawn()?, ProcessTree {}))
    }
}

/// Reviewed commands must stay in a job so cancellation can stop descendants.
#[cfg(windows)]
pub(crate) fn spawn_reviewed(cmd: &mut Command) -> std::io::Result<(Child, ProcessTree)> {
    let limit = parse_mem_limit(std::env::var(MEM_LIMIT_ENV).ok().as_deref());
    win::spawn(cmd, limit, true)
}

#[cfg(target_os = "macos")]
struct ReviewedProcessGroup(libc::pid_t);

#[cfg(target_os = "macos")]
impl Drop for ReviewedProcessGroup {
    fn drop(&mut self) {
        // SAFETY: A negative PID addresses the process group created for this command.
        unsafe { libc::kill(-self.0, libc::SIGKILL) };
    }
}

#[cfg(target_os = "macos")]
fn spawn_reviewed(cmd: &mut Command) -> std::io::Result<(Child, ReviewedProcessGroup)> {
    let child = cmd.process_group(0).spawn()?;
    let pid = child
        .id()
        .ok_or_else(|| std::io::Error::other("spawned process has no PID"))?
        as libc::pid_t;
    Ok((child, ReviewedProcessGroup(pid)))
}

#[cfg(any(windows, target_os = "macos", test))]
pub(crate) async fn capture_reviewed(command: &mut Command) -> anyhow::Result<String> {
    use anyhow::Context;

    #[cfg(any(windows, target_os = "macos"))]
    let (mut child, _tree) = spawn_reviewed(command)?;
    #[cfg(not(any(windows, target_os = "macos")))]
    let (mut child, _tree) = spawn(command)?;
    let stdout = child.stdout.take().context("Missing command stdout")?;
    let stderr = child.stderr.take().context("Missing command stderr")?;
    let (stdout, stderr, status) =
        tokio::try_join!(command_output(stdout), command_output(stderr), async {
            child.wait().await.context("Waiting for reviewed command")
        })?;
    Ok(format!("{status}\n{stdout}{stderr}"))
}

#[cfg(any(windows, target_os = "macos", test))]
const MAX_STREAM_BYTES: usize = 64 * 1024;

#[cfg(any(windows, target_os = "macos", test))]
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
    pub memory_note: Option<String>,
}

/// Stdout of [`wait_lines`]: the outside lines of `init`/`result` are kept at this size maximum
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

/// As [`wait`] for CLI prints the event NDJSON: `on_line` is called for each stdout line as soon as
/// read, and stdout in the result only holds the event `init`/`result` and the lines are not
/// event (maximum size [`KEEP_OTHER_BYTES`]). `on_line` must be fast: it runs intersect with the tube reading.
pub async fn wait_lines(
    child: Child,
    tree: ProcessTree,
    input: Vec<u8>,
    timeout: impl Future<Output = ()>,
    on_line: impl FnMut(&[u8]),
) -> std::io::Result<Finished> {
    let retain = Some(Retain::new(KEEP_OTHER_BYTES));
    wait_with(child, tree, input, timeout, retain, on_line, None).await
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
            _ = &mut stall => unreachable!(),
        }
    };
    // Read before you finish your job.
    let memory_note = tree.memory_limit_note();
    let Some(status) = status else {
        if process.is_some() {
            tracing::warn!(pid, "Provider process wait timed out");
        }
        return Ok(Finished {
            output: None,
            memory_note,
        });
    };
    let status = status?;
    if let Some(process) = process {
        process.exited(status);
    }
    let has_job = tree.has_job();
    // Closing the Windows job handle ends leftover children; elsewhere the tree has no `Drop`.
    #[cfg_attr(not(windows), allow(clippy::drop_non_drop))]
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

#[cfg(windows)]
mod win {
    use std::{
        collections::{HashMap, HashSet},
        ffi::OsString,
        io,
        os::windows::{
            ffi::OsStringExt,
            io::{AsRawHandle, FromRawHandle, OwnedHandle},
        },
        path::PathBuf,
        ptr,
        sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        },
        time::Duration,
    };

    use tokio::process::{Child, Command};
    use windows_sys::Win32::{
        Foundation::{HWND, INVALID_HANDLE_VALUE, LPARAM},
        System::{
            Diagnostics::ToolHelp::{
                CreateToolhelp32Snapshot, TH32CS_SNAPTHREAD, THREADENTRY32, Thread32First,
                Thread32Next,
            },
            IO::{CreateIoCompletionPort, GetQueuedCompletionStatus},
            JobObjects::{
                AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
                JOB_OBJECT_LIMIT_PROCESS_MEMORY, JOBOBJECT_ASSOCIATE_COMPLETION_PORT,
                JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectAssociateCompletionPortInformation,
                JobObjectExtendedLimitInformation, SetInformationJobObject,
            },
            SystemServices::{
                JOB_OBJECT_MSG_ABNORMAL_EXIT_PROCESS, JOB_OBJECT_MSG_EXIT_PROCESS,
                JOB_OBJECT_MSG_NEW_PROCESS, JOB_OBJECT_MSG_PROCESS_MEMORY_LIMIT,
            },
            Threading::{
                CREATE_NO_WINDOW, CREATE_SUSPENDED, OpenProcess, OpenThread,
                PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW, ResumeThread,
                THREAD_SUSPEND_RESUME,
            },
        },
        UI::WindowsAndMessaging::{
            EnumWindows, GetClassNameW, GetWindowThreadProcessId, IsWindowVisible,
        },
    };

    use super::ProcessTree;

    /// A Job Object and its notification gateway.
    /// Hub keeps the job: shut the handle (even when the Hub dies) is Windows shutting down the entire tree.
    /// `handle` declares to close before `port`.
    pub(super) struct Job {
        pub(super) handle: OwnedHandle,
        /// You can either set the memory ceiling or enable the debug log and connect the port.
        port: Option<Arc<OwnedHandle>>,
        /// There's a `watch` stream reading the gate: the touch-to-ceiling notification recorded by that stream.
        watching: bool,
        shared: Arc<Shared>,
        pub(super) limit_mb: Option<u64>,
    }

    /// The state of sharing between [`Job`] and the flow [`watch`].
    #[derive(Default)]
    struct Shared {
        stop: AtomicBool,
        memory_hit: AtomicBool,
    }

    impl Drop for Job {
        fn drop(&mut self) {
            self.shared.stop.store(true, Ordering::Relaxed);
        }
    }

    fn check(ok: i32) -> io::Result<()> {
        if ok == 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(())
        }
    }

    impl Job {
        pub(super) fn new(limit_mb: Option<u64>) -> io::Result<Self> {
            // Security: unnamed job creation, default attribute; return handle is ours.
            let raw = unsafe { CreateJobObjectW(ptr::null(), ptr::null()) };
            if raw.is_null() {
                return Err(io::Error::last_os_error());
            }
            // `raw` is valid and no one else owns it.
            let handle = unsafe { OwnedHandle::from_raw_handle(raw) };

            let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
            info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            if let Some(mb) = limit_mb {
                info.BasicLimitInformation.LimitFlags |= JOB_OBJECT_LIMIT_PROCESS_MEMORY;
                info.ProcessMemoryLimit =
                    usize::try_from(mb.saturating_mul(1024 * 1024)).unwrap_or(usize::MAX);
            }
            // SAFETY: `info` is the exact type and size of the information layer set.
            check(unsafe {
                SetInformationJobObject(
                    handle.as_raw_handle(),
                    JobObjectExtendedLimitInformation,
                    (&raw const info).cast(),
                    size_of_val(&info) as u32,
                )
            })?;

            // Debug log: you need a port to see each process as soon as it's born.
            let watching = tracing::enabled!(tracing::Level::DEBUG);
            let port = (limit_mb.is_some() || watching)
                .then(|| notify_port(&handle).ok().map(Arc::new))
                .flatten();
            let shared = Arc::new(Shared::default());
            let watching = watching && port.is_some();
            if watching && let Some(port) = &port {
                let (port, shared) = (Arc::clone(port), Arc::clone(&shared));
                std::thread::spawn(move || watch(&port, &shared));
            }
            Ok(Self {
                handle,
                port,
                watching,
                shared,
                limit_mb,
            })
        }

        pub(super) fn assign(&self, child: &Child) -> io::Result<()> {
            let process = child
                .raw_handle()
                .ok_or_else(|| io::Error::other("Process has exited"))?;
            // Both hands are still alive during the call.
            check(unsafe { AssignProcessToJobObject(self.handle.as_raw_handle(), process) })
        }

        /// Windows doesn't guarantee that it's always going to send out, so
        /// `false` may not have touched the ceiling.
        pub(super) fn hit_memory_limit(&self) -> bool {
            let Some(port) = &self.port else {
                return false;
            };
            if self.watching {
                return self.shared.memory_hit.load(Ordering::Relaxed);
            }
            let mut hit = false;
            loop {
                let (mut message, mut key, mut overlapped) = (0u32, 0usize, ptr::null_mut());
                // SAFETY: three turns valid; waiting time is 0.
                let ok = unsafe {
                    GetQueuedCompletionStatus(
                        port.as_raw_handle(),
                        &mut message,
                        &mut key,
                        &mut overlapped,
                        0,
                    )
                };
                if ok == 0 {
                    return hit;
                }
                hit |= message == JOB_OBJECT_MSG_PROCESS_MEMORY_LIMIT;
            }
        }
    }

    fn process_image_name(pid: u32) -> Option<String> {
        // SAFETY: open the process to read the exe path only.
        let raw = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
        if raw.is_null() {
            return None;
        }
        // `raw` is valid and no one else owns it.
        let proc = unsafe { OwnedHandle::from_raw_handle(raw) };
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        // `buf` is enough for `len` element `u16`.
        let ok = unsafe {
            QueryFullProcessImageNameW(proc.as_raw_handle(), 0, buf.as_mut_ptr(), &mut len)
        };
        if ok == 0 {
            return None;
        }
        let path = PathBuf::from(OsString::from_wide(&buf[..len as usize]));
        Some(
            path.file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| path.display().to_string()),
        )
    }

    fn visible_console_pids(pids: &[u32]) -> HashSet<u32> {
        struct State {
            wanted: HashSet<u32>,
            found: HashSet<u32>,
        }
        unsafe extern "system" fn visit(hwnd: HWND, lparam: LPARAM) -> i32 {
            // `lparam` refers to `State` who lives during the `EnumWindows` call.
            let state = unsafe { &mut *(lparam as *mut State) };
            // `hwnd` is validly transmitted by `EnumWindows`.
            if unsafe { IsWindowVisible(hwnd) } == 0 {
                return 1;
            }
            let mut pid = 0u32;
            // `pid` is valid.
            unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
            if !state.wanted.contains(&pid) {
                return 1;
            }
            let mut cls = [0u16; 64];
            // `cls` is enough for `cls.len()` element `u16`.
            let n = unsafe { GetClassNameW(hwnd, cls.as_mut_ptr(), cls.len() as i32) };
            if n > 0 && String::from_utf16_lossy(&cls[..n as usize]) == "ConsoleWindowClass" {
                state.found.insert(pid);
            }
            1
        }
        let mut state = State {
            wanted: pids.iter().copied().collect(),
            found: HashSet::new(),
        };
        // `state` lives until `EnumWindows` returns.
        unsafe { EnumWindows(Some(visit), (&raw mut state) as LPARAM) };
        state.found
    }

    /// Diagnostic flow (running only when debug log enabled): read the job port, log progress
    /// process as soon as it's born, and then periodically see what process is in the console window.
    /// The flash window lasts only a few dozen seconds, so it can't wait until the last turn.
    fn watch(port: &OwnedHandle, shared: &Shared) {
        const TICK: Duration = Duration::from_millis(50);
        let mut live: HashMap<u32, String> = HashMap::new();
        let mut flagged: HashSet<u32> = HashSet::new();
        while !shared.stop.load(Ordering::Relaxed) {
            let (mut message, mut key, mut overlapped) = (0u32, 0usize, ptr::null_mut());
            // SAFETY: three turns valid; wait up to 50 ms to check the stop sign.
            let ok = unsafe {
                GetQueuedCompletionStatus(
                    port.as_raw_handle(),
                    &mut message,
                    &mut key,
                    &mut overlapped,
                    TICK.as_millis() as u32,
                )
            };
            if ok != 0 {
                // With the job announcements, `overlapped` has a PID, not a pointer.
                let pid = overlapped as usize as u32;
                match message {
                    JOB_OBJECT_MSG_NEW_PROCESS => {
                        let name = process_image_name(pid).unwrap_or_else(|| "<exited>".into());
                        tracing::debug!(pid, %name, "New process in the Job Object");
                        live.insert(pid, name);
                    }
                    JOB_OBJECT_MSG_EXIT_PROCESS | JOB_OBJECT_MSG_ABNORMAL_EXIT_PROCESS => {
                        live.remove(&pid);
                    }
                    JOB_OBJECT_MSG_PROCESS_MEMORY_LIMIT => {
                        shared.memory_hit.store(true, Ordering::Relaxed);
                    }
                    _ => {}
                }
            }
            if !live.is_empty() {
                let pids: Vec<u32> = live.keys().copied().collect();
                for pid in visible_console_pids(&pids) {
                    if flagged.insert(pid) {
                        let name = live.get(&pid).map(String::as_str).unwrap_or("?");
                        tracing::debug!(pid, name, "Process has a visible console window");
                    }
                }
            }
        }
    }

    fn notify_port(job: &OwnedHandle) -> io::Result<OwnedHandle> {
        // Create a new port, no files attached.
        let raw = unsafe { CreateIoCompletionPort(INVALID_HANDLE_VALUE, ptr::null_mut(), 0, 1) };
        if raw.is_null() {
            return Err(io::Error::last_os_error());
        }
        // `raw` is valid and no one else owns it.
        let port = unsafe { OwnedHandle::from_raw_handle(raw) };
        let link = JOBOBJECT_ASSOCIATE_COMPLETION_PORT {
            CompletionKey: ptr::null_mut(),
            CompletionPort: port.as_raw_handle(),
        };
        // SAFETY: `link` is the exact type and size of the information layer set.
        check(unsafe {
            SetInformationJobObject(
                job.as_raw_handle(),
                JobObjectAssociateCompletionPortInformation,
                (&raw const link).cast(),
                size_of_val(&link) as u32,
            )
        })?;
        Ok(port)
    }

    /// To run a modest process in the suspended state. `std` does not release the handle of
    /// The mainstream should find the current in the pid.
    fn resume(pid: u32) -> io::Result<()> {
        // SUREFITY: take the flow list; the return handle belongs to me.
        let raw = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0) };
        if raw == INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error());
        }
        // `raw` is valid and no one else owns it.
        let snapshot = unsafe { OwnedHandle::from_raw_handle(raw) };
        let mut entry = THREADENTRY32 {
            dwSize: size_of::<THREADENTRY32>() as u32,
            ..Default::default()
        };
        let mut resumed = false;
        // `entry.dwSize` has it right.
        let mut more = unsafe { Thread32First(snapshot.as_raw_handle(), &mut entry) };
        while more != 0 {
            if entry.th32OwnerProcessID == pid {
                // SAFETY: open the stream with id; return handle (if any) belongs to me.
                let thread = unsafe { OpenThread(THREAD_SUSPEND_RESUME, 0, entry.th32ThreadID) };
                if !thread.is_null() {
                    // `thread` is valid and no one else owns it.
                    let thread = unsafe { OwnedHandle::from_raw_handle(thread) };
                    // The handle is THREAD_SUSPEND_RESUME.
                    let before = unsafe { ResumeThread(thread.as_raw_handle()) };
                    resumed |= before != u32::MAX && before > 0;
                }
            }
            // Security: as above.
            more = unsafe { Thread32Next(snapshot.as_raw_handle(), &mut entry) };
        }
        if resumed {
            Ok(())
        } else {
            Err(io::Error::other("Could not find the suspended thread"))
        }
    }

    /// Create the progression in the pendulum, attach it to the job and run it: your progression.
    /// It's open (shim `.cmd`, node...) definitely in the job, no gaps in the middle.
    /// Open and close.
    pub(super) fn spawn(
        cmd: &mut Command,
        limit_mb: Option<u64>,
        require_job: bool,
    ) -> io::Result<(Child, ProcessTree)> {
        let job = match Job::new(limit_mb) {
            Ok(job) => Some(job),
            Err(e) if require_job => return Err(e),
            Err(e) => {
                tracing::warn!("Could not create the Job Object. Running without it: {e}");
                None
            }
        };
        if let Some(job) = job {
            cmd.creation_flags(CREATE_NO_WINDOW | CREATE_SUSPENDED);
            let mut child = cmd.spawn()?;
            let assigned = match job.assign(&child) {
                Ok(()) => true,
                Err(e) if require_job => {
                    if let Err(error) = child.start_kill() {
                        tracing::warn!(%error, "Could not kill unassigned suspended process");
                    }
                    return Err(e);
                }
                Err(e) => {
                    tracing::warn!("Could not assign the process to the Job Object: {e}");
                    false
                }
            };
            let started = match child.id() {
                Some(pid) => resume(pid),
                None => Err(io::Error::other("Process has exited")),
            };
            match started {
                Ok(()) => {
                    let job = assigned.then_some(job);
                    return Ok((child, ProcessTree { job }));
                }
                // The process is still pending, no orders have been executed: leave and reopen as usual.
                Err(e) => {
                    if let Err(error) = child.start_kill() {
                        tracing::warn!(%error, "Could not kill process after resume failed");
                    }
                    if require_job {
                        return Err(e);
                    }
                    tracing::warn!(
                        "Could not resume the process. Relaunching without a Job Object: {e}"
                    );
                }
            }
        }
        cmd.creation_flags(CREATE_NO_WINDOW);
        Ok((cmd.spawn()?, ProcessTree { job: None }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mem_limit_env_values() {
        assert_eq!(parse_mem_limit(None), Some(DEFAULT_MEM_LIMIT_MB));
        assert_eq!(parse_mem_limit(Some("")), Some(DEFAULT_MEM_LIMIT_MB));
        assert_eq!(parse_mem_limit(Some(" 2048 ")), Some(2048));
        assert_eq!(parse_mem_limit(Some("off")), None);
        assert_eq!(parse_mem_limit(Some("OFF")), None);
        assert_eq!(parse_mem_limit(Some("0")), None);
        assert_eq!(parse_mem_limit(Some("8GB")), Some(DEFAULT_MEM_LIMIT_MB));
    }

    #[tokio::test]
    async fn drain_reports_each_line_and_keeps_everything() {
        // Two pieces: the second line is cut between the two readings, the last line has no `\n`.
        let pipe = AsyncReadExt::chain(&b"mot\nha"[..], &b"i\n\nba"[..]);
        let (mut buf, mut lines) = (Vec::new(), Vec::new());
        drain(Some(pipe), &mut buf, None, |l| {
            lines.push(String::from_utf8_lossy(l).into_owned())
        })
        .await;
        assert_eq!(lines, ["mot", "hai", "", "ba"]);
        assert_eq!(buf, b"mot\nhai\n\nba");
    }

    /// Read `input` byte by `step` byte; return the withholding and the line number reported.
    async fn retained(input: &[u8], step: usize, limit: usize) -> (String, usize) {
        let (mut tx, rx) = tokio::io::duplex(step);
        let (mut buf, mut lines) = (Vec::new(), 0);
        let feed = async move {
            tx.write_all(input).await.unwrap();
        };
        tokio::join!(
            feed,
            drain(Some(rx), &mut buf, Some(Retain::new(limit)), |_| lines += 1)
        );
        (String::from_utf8(buf).unwrap(), lines)
    }

    #[tokio::test]
    async fn stream_output_keeps_only_what_is_read_back() {
        let input = concat!(
            "warning: khong dang nhap\n",
            "{\"type\":\"system\",\"subtype\":\"init\"}\n",
            "{\"type\":\"assistant\",\"message\":{}}\n",
            "{\"type\":\"user\",\"message\":{}}\r\n",
            "{\"event\":\"init\",\"conversation_id\":\"c\"}\n",
            "{\"event\":\"step_update\",\"step_update\":{}}\n",
            "log giua\n",
            "{\"event\":\"result\",\"result\":{}}\n",
            "{\"type\":\"rate_limit_event\"}\n",
            "{\"type\":\"result\",\"result\":\"xong\"}",
        );
        let want = concat!(
            "warning: khong dang nhap\n",
            "{\"type\":\"system\",\"subtype\":\"init\"}\n",
            "{\"event\":\"init\",\"conversation_id\":\"c\"}\n",
            "log giua\n",
            "{\"event\":\"result\",\"result\":{}}\n",
            "{\"type\":\"result\",\"result\":\"xong\"}",
        );
        for step in [1, 7, 4096] {
            assert_eq!(
                retained(input.as_bytes(), step, 1000).await,
                (want.into(), 10)
            );
        }
        // The old `json` form remains the same: an object, a plate, envelope a
        // line or multiple lines (even the inside cage element looks like an event).
        for old in [
            "{\"is_error\":false,\"result\":\"ok\"}",
            "[{\"type\":\"system\"},{\"type\":\"result\"}]\n",
            "{\"conversation_id\":\"c\",\"status\":\"SUCCESS\"}\n",
            "{\n  \"status\": \"SUCCESS\",\n  \"steps\": [\n    {\"type\": \"tool\"}\n  ]\n}\n",
        ] {
            assert_eq!(retained(old.as_bytes(), 5, 1000).await.0, old);
        }
    }

    #[tokio::test]
    async fn stream_output_is_bounded() {
        let mut input = String::from("loi dau tien\n{\"event\":\"init\"}\n");
        for i in 0..2000 {
            input.push_str(&format!("{{\"type\":\"user\",\"n\":{i}}}\nlog {i}\n"));
        }
        input.push_str("{\"type\":\"result\"}\n");
        for step in [13, 64 * 1024] {
            let (out, _) = retained(input.as_bytes(), step, 100).await;
            // Only clean once each reading, so it's still about twice naked.
            assert!(out.len() < 300, "{}", out.len());
            assert!(
                out.starts_with("loi dau tien\n{\"event\":\"init\"}\n"),
                "{out}"
            );
            assert!(out.ends_with("log 1999\n{\"type\":\"result\"}\n"), "{out}");
            assert!(!out.contains("\"user\""));
        }
        // A usually longer line than the ceiling (the old `json` array) remains intact.
        let long = format!("a\n[\"{}\"]\n", "x".repeat(500));
        assert_eq!(retained(long.as_bytes(), 32, 100).await.0, long);
    }

    #[cfg(windows)]
    mod windows {
        use std::{
            os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
            process::Stdio,
            ptr,
            time::Duration,
        };

        use tokio::process::Command;
        use windows_sys::Win32::{
            Foundation::WAIT_OBJECT_0,
            System::{
                JobObjects::{
                    JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOB_OBJECT_LIMIT_PROCESS_MEMORY,
                    JOBOBJECT_BASIC_PROCESS_ID_LIST, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
                    JobObjectBasicProcessIdList, JobObjectExtendedLimitInformation,
                    QueryInformationJobObject,
                },
                Threading::{OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject},
            },
        };

        use super::super::{ProcessTree, wait, win};

        fn limits(job: &win::Job) -> JOBOBJECT_EXTENDED_LIMIT_INFORMATION {
            let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
            // `info` is the exact type and size of the information class in question.
            let ok = unsafe {
                QueryInformationJobObject(
                    job.handle.as_raw_handle(),
                    JobObjectExtendedLimitInformation,
                    (&raw mut info).cast(),
                    size_of_val(&info) as u32,
                    ptr::null_mut(),
                )
            };
            assert_ne!(ok, 0, "{}", std::io::Error::last_os_error());
            info
        }

        /// Pid processes are in the job (maximum 16).
        fn pids(job: &win::Job) -> Vec<u32> {
            #[repr(C)]
            struct List {
                head: JOBOBJECT_BASIC_PROCESS_ID_LIST,
                rest: [usize; 15],
            }
            // SAFETY: only include integers, the integer zero being the valid value.
            let mut list: List = unsafe { std::mem::zeroed() };
            // The buffer is enough for 16 pids.
            let ok = unsafe {
                QueryInformationJobObject(
                    job.handle.as_raw_handle(),
                    JobObjectBasicProcessIdList,
                    (&raw mut list).cast(),
                    size_of::<List>() as u32,
                    ptr::null_mut(),
                )
            };
            assert_ne!(ok, 0, "{}", std::io::Error::last_os_error());
            let n = list.head.NumberOfProcessIdsInList as usize;
            let first = (&raw const list)
                .cast::<u8>()
                .wrapping_add(std::mem::offset_of!(
                    JOBOBJECT_BASIC_PROCESS_ID_LIST,
                    ProcessIdList
                ))
                .cast::<usize>();
            // Windows has just recorded `n` pid sequentially from `ProcessIdList`.
            (0..n).map(|i| unsafe { *first.add(i) } as u32).collect()
        }

        #[test]
        fn job_sets_kill_on_close_and_memory_cap() {
            let job = win::Job::new(Some(512)).unwrap();
            let info = limits(&job);
            assert_eq!(
                info.BasicLimitInformation.LimitFlags,
                JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE | JOB_OBJECT_LIMIT_PROCESS_MEMORY
            );
            assert_eq!(info.ProcessMemoryLimit, 512 * 1024 * 1024);

            let open = win::Job::new(None).unwrap();
            assert_eq!(
                limits(&open).BasicLimitInformation.LimitFlags,
                JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE
            );
        }

        /// There's no job that keeps the process going: waiting until it's over.
        /// And then you pay back what you've read, and you don't report too late.
        #[tokio::test]
        async fn without_a_job_output_survives_a_lingering_grandchild() {
            let mut cmd = Command::new("cmd");
            cmd.args(["/c", "echo truoc& start /b ping -n 12 127.0.0.1"])
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .kill_on_drop(true);
            let child = cmd.spawn().unwrap();
            let tree = ProcessTree { job: None };
            let done = wait(child, tree, Vec::new(), Duration::from_secs(8))
                .await
                .unwrap();
            let out = done.output.expect("expected the main process to exit");
            assert!(out.status.success());
            assert!(String::from_utf8_lossy(&out.stdout).contains("truoc"));
        }

        /// More than the buffer of the tube in both stdin and stdout: not penetrated.
        #[tokio::test]
        async fn large_input_and_output_do_not_deadlock() {
            let mut cmd = Command::new("cmd");
            cmd.args(["/c", "findstr x"])
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .kill_on_drop(true);
            let (child, tree) = win::spawn(&mut cmd, Some(512), false).unwrap();
            let input = "xxxxxxxxxxxxxxxx\r\n".repeat(50_000).into_bytes();
            let len = input.len();
            let done = wait(child, tree, input, Duration::from_secs(60))
                .await
                .unwrap();
            assert_eq!(
                done.output
                    .expect("process should finish before the timeout")
                    .stdout
                    .len(),
                len
            );
        }

        #[tokio::test]
        async fn spawned_process_runs_and_keeps_its_output() {
            let mut cmd = Command::new("cmd");
            cmd.args(["/c", "echo xin chao"]).stdout(Stdio::piped());
            let (child, mut tree) = win::spawn(&mut cmd, Some(512), false).unwrap();
            assert!(tree.job.is_some());
            let out = tokio::time::timeout(Duration::from_secs(20), child.wait_with_output())
                .await
                .expect("process should resume")
                .unwrap();
            assert!(out.status.success());
            assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "xin chao");
            assert_eq!(tree.memory_limit_note(), None);
        }

        #[tokio::test]
        async fn dropping_the_tree_kills_descendants() {
            let mut cmd = Command::new("cmd");
            cmd.args(["/c", "ping", "-n", "60", "127.0.0.1"])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null());
            // No kill_on_drop: only job is allowed to turn off this tree.
            let (child, tree) = win::spawn(&mut cmd, None, true).unwrap();
            let job = tree.job.as_ref().expect("job");
            let parent = child.id().unwrap();
            let mut members = Vec::new();
            for _ in 0..200 {
                members = pids(job);
                if members.iter().any(|p| *p != parent) {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            assert!(
                members.contains(&parent) && members.len() >= 2,
                "{members:?}"
            );
            let handles: Vec<OwnedHandle> = members
                .iter()
                .map(|pid| {
                    // SAFETY: open the process in pid, just wait for it to come out.
                    let h = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, *pid) };
                    assert!(!h.is_null(), "Could not open process {pid}");
                    // `h` is valid and no one else owns it.
                    unsafe { OwnedHandle::from_raw_handle(h) }
                })
                .collect();
            drop(tree);
            for h in &handles {
                // The handle has the right to SYNCHRONISE.
                let waited = unsafe { WaitForSingleObject(h.as_raw_handle(), 5000) };
                assert_eq!(
                    waited, WAIT_OBJECT_0,
                    "A process survived after closing the Job Object"
                );
            }
        }

        /// Please a larger pane than the ceiling: Windows refuses so no memory is taken.
        #[tokio::test]
        async fn allocation_over_the_cap_is_refused_and_reported() {
            let mut cmd = Command::new("powershell");
            cmd.args([
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                "$ErrorActionPreference = 'Stop'; $a = New-Object byte[] 400MB; 'ok'",
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
            let (child, mut tree): (_, ProcessTree) =
                win::spawn(&mut cmd, Some(300), false).unwrap();
            let out = tokio::time::timeout(Duration::from_secs(60), child.wait_with_output())
                .await
                .unwrap()
                .unwrap();
            assert!(!out.status.success(), "{out:?}");
            let note = tree
                .memory_limit_note()
                .expect("expected the memory limit to be detected");
            assert!(note.contains("300 MB"), "{note}");
        }
    }
}
