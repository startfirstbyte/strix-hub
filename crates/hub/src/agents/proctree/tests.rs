use super::*;

#[cfg(unix)]
mod unix;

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
        // SAFETY: `info` is the exact type and size of the information class in question.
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
        // SAFETY: `List` holds only integers, and zero is a valid value for each.
        let mut list: List = unsafe { std::mem::zeroed() };
        // SAFETY: the job handle is open, and `list` is a writable buffer of the given size.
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
        (0..n)
            .map(|i| {
                // SAFETY: Windows has just written `n` process IDs in a row from `ProcessIdList`,
                // and `list` has room for 16.
                unsafe { *first.add(i) as u32 }
            })
            .collect()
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
                // SAFETY: the call takes plain values and returns a new handle or null.
                let h = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, *pid) };
                assert!(!h.is_null(), "Could not open process {pid}");
                // SAFETY: `h` was just opened and checked, and nothing else owns or closes it.
                unsafe { OwnedHandle::from_raw_handle(h) }
            })
            .collect();
        drop(tree);
        for h in &handles {
            // SAFETY: `h` is open with the SYNCHRONIZE right the call needs.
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
        let (child, mut tree): (_, ProcessTree) = win::spawn(&mut cmd, Some(300), false).unwrap();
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
