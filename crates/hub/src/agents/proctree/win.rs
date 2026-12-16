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
            CreateToolhelp32Snapshot, TH32CS_SNAPTHREAD, THREADENTRY32, Thread32First, Thread32Next,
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
        // SAFETY: null attributes and a null name are allowed. The call reads no other memory.
        let raw = unsafe { CreateJobObjectW(ptr::null(), ptr::null()) };
        if raw.is_null() {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: `raw` was just opened and checked, and nothing else owns or closes it.
        let handle = unsafe { OwnedHandle::from_raw_handle(raw) };

        let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        if let Some(mb) = limit_mb {
            info.BasicLimitInformation.LimitFlags |= JOB_OBJECT_LIMIT_PROCESS_MEMORY;
            info.ProcessMemoryLimit =
                usize::try_from(mb.saturating_mul(1024 * 1024)).unwrap_or(usize::MAX);
        }
        // SAFETY: the job handle is open, and `info` is a live value of the type and size that
        // this information class requires.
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
        // SAFETY: `self` and `child` keep both handles open during the call.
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
            // SAFETY: `port` is open, and the three out-pointers refer to live locals that the
            // call may write.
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
    // SAFETY: the call takes plain values and returns a new handle or null.
    let raw = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if raw.is_null() {
        return None;
    }
    // SAFETY: `raw` was just opened and checked, and nothing else owns or closes it.
    let proc = unsafe { OwnedHandle::from_raw_handle(raw) };
    let mut buf = [0u16; 1024];
    let mut len = buf.len() as u32;
    // SAFETY: `proc` is open, and `buf` holds the `len` UTF-16 units the call may write.
    let ok =
        unsafe { QueryFullProcessImageNameW(proc.as_raw_handle(), 0, buf.as_mut_ptr(), &mut len) };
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
        // SAFETY: `lparam` is the pointer passed to `EnumWindows` below. `state` outlives that
        // call, and nothing else uses it meanwhile.
        let state = unsafe { &mut *(lparam as *mut State) };
        // SAFETY: the call only reads the window that `hwnd` names and accepts a stale handle.
        if unsafe { IsWindowVisible(hwnd) } == 0 {
            return 1;
        }
        let mut pid = 0u32;
        // SAFETY: `pid` is a live `u32` the call may write. A stale `hwnd` is accepted.
        unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
        if !state.wanted.contains(&pid) {
            return 1;
        }
        let mut cls = [0u16; 64];
        // SAFETY: `cls` holds the `cls.len()` UTF-16 units the call may write.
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
    // SAFETY: `visit` has the required signature, and `state` lives until `EnumWindows` returns.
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
        // SAFETY: `port` is open, and the three out-pointers refer to live locals that the call
        // may write. The short timeout lets the loop check `stop`.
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
            record_job_message(message, pid, shared, &mut live);
        }
        report_console_windows(&live, &mut flagged);
    }
}

fn record_job_message(message: u32, pid: u32, shared: &Shared, live: &mut HashMap<u32, String>) {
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

/// Log each process once when its console window becomes visible.
fn report_console_windows(live: &HashMap<u32, String>, flagged: &mut HashSet<u32>) {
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

fn notify_port(job: &OwnedHandle) -> io::Result<OwnedHandle> {
    // SAFETY: an invalid file handle and a null port ask for a new port with no file attached.
    let raw = unsafe { CreateIoCompletionPort(INVALID_HANDLE_VALUE, ptr::null_mut(), 0, 1) };
    if raw.is_null() {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: `raw` was just opened and checked, and nothing else owns or closes it.
    let port = unsafe { OwnedHandle::from_raw_handle(raw) };
    let link = JOBOBJECT_ASSOCIATE_COMPLETION_PORT {
        CompletionKey: ptr::null_mut(),
        CompletionPort: port.as_raw_handle(),
    };
    // SAFETY: the job handle is open, and `link` is a live value of the type and size that this
    // information class requires.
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
    // SAFETY: the call takes plain values and returns a new handle or an invalid one.
    let raw = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0) };
    if raw == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: `raw` was just opened and checked, and nothing else owns or closes it.
    let snapshot = unsafe { OwnedHandle::from_raw_handle(raw) };
    let mut entry = THREADENTRY32 {
        dwSize: size_of::<THREADENTRY32>() as u32,
        ..Default::default()
    };
    let mut resumed = false;
    // SAFETY: `snapshot` is open, and `entry.dwSize` is set to the size of `entry`.
    let mut more = unsafe { Thread32First(snapshot.as_raw_handle(), &mut entry) };
    while more != 0 {
        if entry.th32OwnerProcessID == pid {
            // SAFETY: the call takes plain values and returns a new handle or null.
            let thread = unsafe { OpenThread(THREAD_SUSPEND_RESUME, 0, entry.th32ThreadID) };
            if !thread.is_null() {
                // SAFETY: `thread` was just opened and checked, and nothing else owns or closes it.
                let thread = unsafe { OwnedHandle::from_raw_handle(thread) };
                // SAFETY: `thread` is open with the THREAD_SUSPEND_RESUME right the call needs.
                let before = unsafe { ResumeThread(thread.as_raw_handle()) };
                resumed |= before != u32::MAX && before > 0;
            }
        }
        // SAFETY: `snapshot` is open, and `entry.dwSize` is still set.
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
    if let Some(job) = job
        && let Some(launched) = spawn_in_job(cmd, job, require_job)?
    {
        return Ok(launched);
    }
    cmd.creation_flags(CREATE_NO_WINDOW);
    Ok((cmd.spawn()?, ProcessTree { job: None }))
}

/// Start the process suspended, put it in the job and resume it. `None` means it could not resume.
/// The suspended process is then asked to stop, which may fail with only a warning, and the caller
/// may launch it again without a job.
fn spawn_in_job(
    cmd: &mut Command,
    job: Job,
    require_job: bool,
) -> io::Result<Option<(Child, ProcessTree)>> {
    cmd.creation_flags(CREATE_NO_WINDOW | CREATE_SUSPENDED);
    let mut child = cmd.spawn()?;
    let assigned = assign_or_kill(&job, &mut child, require_job)?;
    let started = match child.id() {
        Some(pid) => resume(pid),
        None => Err(io::Error::other("Process has exited")),
    };
    match started {
        Ok(()) => {
            let job = assigned.then_some(job);
            Ok(Some((child, ProcessTree { job })))
        }
        // The process is still pending, no orders have been executed: leave and reopen as usual.
        Err(e) => {
            if let Err(error) = child.start_kill() {
                tracing::warn!(%error, "Could not kill process after resume failed");
            }
            if require_job {
                return Err(e);
            }
            tracing::warn!("Could not resume the process. Relaunching without a Job Object: {e}");
            Ok(None)
        }
    }
}

/// Return whether the process is in the job. If the job is required, a failure asks the
/// process to stop and returns the error.
fn assign_or_kill(job: &Job, child: &mut Child, require_job: bool) -> io::Result<bool> {
    match job.assign(child) {
        Ok(()) => Ok(true),
        Err(e) if require_job => {
            if let Err(error) = child.start_kill() {
                tracing::warn!(%error, "Could not kill unassigned suspended process");
            }
            Err(e)
        }
        Err(e) => {
            tracing::warn!("Could not assign the process to the Job Object: {e}");
            Ok(false)
        }
    }
}
