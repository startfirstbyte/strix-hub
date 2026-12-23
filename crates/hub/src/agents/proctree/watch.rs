//! macOS loses the parent link of a process once its parent exits, so the processes of a turn are
//! recorded while it runs, from the fork events of kqueue. A parent that exits before its children
//! can be listed is still missed.

use std::{
    collections::BTreeSet,
    io,
    os::fd::{AsRawFd, FromRawFd, OwnedFd},
    sync::Arc,
    thread::JoinHandle,
};

/// The user event that ends the recording.
const STOP: usize = 0;

/// How often the records of ended processes are dropped, so that a reused PID is not signalled.
const PRUNE_INTERVAL: libc::timespec = libc::timespec {
    tv_sec: 0,
    tv_nsec: 500_000_000,
};

pub(super) struct Watch {
    queue: Arc<OwnedFd>,
    thread: JoinHandle<BTreeSet<libc::pid_t>>,
}

impl Watch {
    /// Record the processes below `root` until [`Watch::finish`].
    pub(super) fn start(root: libc::pid_t) -> io::Result<Self> {
        // SAFETY: `kqueue` takes no arguments.
        let queue = unsafe { libc::kqueue() };
        if queue < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: The descriptor was just opened and nothing else owns it.
        let queue = Arc::new(unsafe { OwnedFd::from_raw_fd(queue) });
        change(&queue, STOP, libc::EVFILT_USER, libc::EV_ADD, 0)?;
        watch_forks(&queue, root)?;
        let thread = std::thread::Builder::new()
            .name("turn-processes".into())
            .spawn({
                let queue = queue.clone();
                move || record(&queue, root)
            })?;
        Ok(Self { queue, thread })
    }

    /// Stop recording. Returns the processes seen below the root that, or whose group, still live.
    pub(super) fn finish(self) -> BTreeSet<libc::pid_t> {
        if let Err(error) = change(&self.queue, STOP, libc::EVFILT_USER, 0, libc::NOTE_TRIGGER) {
            // Joining would wait for a thread that cannot be told to stop.
            tracing::warn!(%error, "Could not end the process record of a turn");
            return BTreeSet::new();
        }
        self.thread.join().unwrap_or_else(|_| {
            tracing::warn!("The process record of a turn failed");
            BTreeSet::new()
        })
    }
}

fn change(queue: &OwnedFd, ident: usize, filter: i16, flags: u16, fflags: u32) -> io::Result<()> {
    let event = libc::kevent {
        ident,
        filter,
        flags,
        fflags,
        data: 0,
        udata: std::ptr::null_mut(),
    };
    // SAFETY: One change is read from `event`, and no events are returned.
    let result = unsafe {
        libc::kevent(
            queue.as_raw_fd(),
            &event,
            1,
            std::ptr::null_mut(),
            0,
            std::ptr::null(),
        )
    };
    if result < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

fn watch_forks(queue: &OwnedFd, pid: libc::pid_t) -> io::Result<()> {
    change(
        queue,
        pid as usize,
        libc::EVFILT_PROC,
        libc::EV_ADD | libc::EV_CLEAR,
        libc::NOTE_FORK,
    )
}

fn record(queue: &OwnedFd, root: libc::pid_t) -> BTreeSet<libc::pid_t> {
    let mut seen = BTreeSet::new();
    add_children(queue, root, &mut seen);
    // SAFETY: `kevent` is plain data, and only the entries that the kernel filled are read.
    let mut events: [libc::kevent; 16] = unsafe { std::mem::zeroed() };
    loop {
        // SAFETY: The kernel writes at most `events.len()` entries.
        let count = unsafe {
            libc::kevent(
                queue.as_raw_fd(),
                std::ptr::null(),
                0,
                events.as_mut_ptr(),
                events.len() as libc::c_int,
                &PRUNE_INTERVAL,
            )
        };
        let Ok(count) = usize::try_from(count) else {
            let error = io::Error::last_os_error();
            if error.kind() == io::ErrorKind::Interrupted {
                continue;
            }
            tracing::warn!(%error, "Could not record the processes of a turn");
            break;
        };
        let events = &events[..count];
        for event in events.iter().filter(|e| e.filter == libc::EVFILT_PROC) {
            add_children(queue, event.ident as libc::pid_t, &mut seen);
        }
        if events.iter().any(|e| e.filter == libc::EVFILT_USER) {
            break;
        }
        seen.retain(|&pid| lives(pid));
    }
    // A fork right before the stop may not be reported yet.
    for parent in std::iter::once(root).chain(seen.clone()) {
        add_children(queue, parent, &mut seen);
    }
    seen.retain(|&pid| lives(pid));
    seen
}

/// Record the children of `parent` and theirs, and watch each for more.
fn add_children(queue: &OwnedFd, parent: libc::pid_t, seen: &mut BTreeSet<libc::pid_t>) {
    for pid in children_of(parent) {
        if !seen.insert(pid) {
            continue;
        }
        if let Err(error) = watch_forks(queue, pid) {
            // The process already ended. Its group stays on record.
            tracing::debug!(%error, pid, "Could not watch a process of a turn");
        }
        add_children(queue, pid, seen);
    }
}

fn children_of(parent: libc::pid_t) -> Vec<libc::pid_t> {
    let mut children: Vec<libc::pid_t> = vec![0; 256];
    loop {
        // SAFETY: The kernel writes at most the given number of bytes.
        let result = unsafe {
            libc::proc_listchildpids(
                parent,
                children.as_mut_ptr().cast(),
                std::mem::size_of_val(children.as_slice()) as libc::c_int,
            )
        };
        if result < 0 {
            let error = io::Error::last_os_error();
            tracing::debug!(%error, parent, "Could not list the children of a process of a turn");
            return Vec::new();
        }
        // The unit of the result differs between macOS releases, so a filled last entry tells
        // that the list may be cut.
        if children.last() == Some(&0) {
            break;
        }
        children.resize(children.len() * 2, 0);
    }
    children.retain(|&pid| pid > 0);
    children
}

/// Whether the process or the group it leads still exists.
fn lives(pid: libc::pid_t) -> bool {
    // SAFETY: Signal 0 only checks whether the process or group exists.
    unsafe { libc::kill(pid, 0) == 0 || libc::kill(-pid, 0) == 0 }
}
