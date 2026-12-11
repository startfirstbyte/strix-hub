//! Cây tiến trình của một lượt agent. Trên Windows mỗi lượt nằm trong
//! một Job Object riêng: bỏ [`ProcessTree`] (xong lượt, quá giờ, bị dừng, Hub tắt) thì
//! cả cây bị tắt; Hub bị giết hay treo máy giữa chừng thì hệ điều hành đóng handle của
//! job nên cây cũng tắt theo. Mỗi tiến trình trong cây còn có trần bộ nhớ.
//!
//! Hệ khác Windows: không làm gì thêm, vẫn như `Command::spawn`.

use std::{collections::VecDeque, future::Future, process::Output, time::Duration};

use serde::{Deserialize, de::IgnoredAny};
use serde_json::Value;
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWriteExt},
    process::{Child, Command},
};

/// Tiến trình chính đã thoát và job đã đóng: chờ đọc nốt output tối đa chừng này.
const DRAIN_TIMEOUT: Duration = Duration::from_secs(5);

/// Biến đặt trần bộ nhớ mỗi tiến trình, tính bằng MB; `off` hoặc `0` là bỏ trần.
pub const MEM_LIMIT_ENV: &str = "STRIX_MEM_LIMIT_MB";

/// Trần mặc định: rộng để CLI chạy bằng node, `cargo build`, linker không bị cụt,
/// chỉ chặn tiến trình phình bất thường.
pub const DEFAULT_MEM_LIMIT_MB: u64 = 8 * 1024;

/// Đọc giá trị của [`MEM_LIMIT_ENV`]; `None` là không đặt trần.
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
                "{MEM_LIMIT_ENV}={v} không phải số MB; dùng mặc định {DEFAULT_MEM_LIMIT_MB}"
            );
            Some(DEFAULT_MEM_LIMIT_MB)
        }
    }
}

/// Giữ cây tiến trình của một lượt; bỏ giá trị này là tắt mọi tiến trình còn lại.
pub struct ProcessTree {
    #[cfg(windows)]
    job: Option<win::Job>,
}

impl ProcessTree {
    /// Có job giữ cả cây: bỏ giá trị này thì tiến trình còn sót chắc chắn bị tắt.
    fn has_job(&self) -> bool {
        #[cfg(windows)]
        return self.job.is_some();
        #[cfg(not(windows))]
        false
    }

    /// Câu giải thích nếu trong cây đã có tiến trình bị từ chối cấp thêm bộ nhớ vì
    /// chạm trần.
    pub fn memory_limit_note(&mut self) -> Option<String> {
        #[cfg(windows)]
        if let Some(job) = &self.job
            && job.hit_memory_limit()
        {
            return Some(format!(
                "Có tiến trình của lượt chạm trần bộ nhớ {} MB (đổi bằng biến {MEM_LIMIT_ENV}, `off` để bỏ trần)",
                job.limit_mb.unwrap_or_default()
            ));
        }
        None
    }
}

/// Mở tiến trình của một lượt. Trên Windows hàm này đặt luôn cờ tạo tiến trình
/// (không bật cửa sổ console). Không tạo hay gán được job thì ghi log và vẫn chạy.
pub fn spawn(cmd: &mut Command) -> std::io::Result<(Child, ProcessTree)> {
    #[cfg(windows)]
    {
        let limit = parse_mem_limit(std::env::var(MEM_LIMIT_ENV).ok().as_deref());
        win::spawn(cmd, limit)
    }
    #[cfg(not(windows))]
    {
        Ok((cmd.spawn()?, ProcessTree {}))
    }
}

/// Kết quả chờ một lượt.
pub struct Finished {
    /// `None` là quá giờ.
    pub output: Option<Output>,
    /// Xem [`ProcessTree::memory_limit_note`].
    pub memory_note: Option<String>,
}

/// Stdout của [`wait_lines`]: các dòng ngoài `init`/`result` được giữ tối đa cỡ chừng này
/// (quá gấp đôi thì bỏ dòng cũ cho về mức này).
const KEEP_OTHER_BYTES: usize = 4 * 1024 * 1024;

#[derive(Debug, PartialEq, Eq)]
enum LineKind {
    /// Sự kiện giữa lượt (lời model, kết quả công cụ...): không nơi nào đọc lại.
    Drop,
    /// `init` hoặc `result`: luôn giữ.
    Pin,
    /// Không phải sự kiện: thông báo lỗi, log, kết quả dạng `json` cũ.
    Other,
}

/// Chỉ coi là sự kiện khi cả dòng là một object bắt đầu ngay đầu dòng: dòng thụt vào là một
/// phần của JSON viết nhiều dòng.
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
        // Envelope kết quả của agy dạng `json` cũ.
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
    if is(name, "result") || is(name, "init") || is(&head.subtype, "init")
        || ["thread.started", "turn.completed", "turn.failed", "error"].iter().any(|n| is(name, n))
        || (is(name, "item.completed") && head.item.as_ref().is_some_and(|v| v.r#type.as_deref() == Some("agent_message")))
    {
        LineKind::Pin
    } else {
        LineKind::Drop
    }
}

/// Chọn dòng stdout được giữ lại để bộ nhớ không phình theo độ dài của lượt.
struct Retain {
    limit: usize,
    /// Đã gặp dòng thường đầu tiên có chữ (dùng làm thông báo lỗi, luôn giữ).
    seen_other: bool,
    /// Dòng thường có thể bỏ khi quá trần: (vị trí trong `buf`, độ dài), cũ trước.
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

    /// `line` sắp được đặt ở vị trí `at` của `buf`; `false` là bỏ.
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

    /// Quá gấp đôi trần thì bỏ các dòng thường cũ nhất (luôn chừa dòng mới nhất: kết quả
    /// dạng `json` cũ là một dòng). Trả về số byte đã bỏ khỏi `buf`.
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
        // Mọi dòng còn lại đứng sau các dòng vừa bỏ.
        for line in &mut self.loose {
            line.0 -= freed;
        }
        freed
    }
}

/// Đọc tới hết ống, dồn vào `buf` (có `retain` thì chỉ giữ các dòng nó chọn). Bị bỏ giữa
/// chừng thì phần đã đọc vẫn còn. Mọi dòng được đưa cho `on_line` (không kèm `\n`) ngay khi
/// đọc xong; dòng cuối không có `\n` thì đưa khi ống đóng.
async fn drain(
    pipe: Option<impl AsyncRead + Unpin>,
    buf: &mut Vec<u8>,
    mut retain: Option<Retain>,
    mut on_line: impl FnMut(&[u8]),
) {
    let Some(mut pipe) = pipe else {
        return;
    };
    // Hết phần giữ lại (cũng là đầu dòng đang đọc dở), và chỗ đã tìm `\n` tới.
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
        // Khép khoảng trống của các dòng đã bỏ, một lần cho cả mẻ đọc.
        buf.drain(kept..start);
        if let Some(r) = &mut retain {
            kept -= r.compact(buf);
            // Trả lại bộ nhớ sau một dòng rất dài đã bỏ.
            if buf.capacity() > 4 * KEEP_OTHER_BYTES && buf.len() < buf.capacity() / 4 {
                buf.shrink_to(buf.len() * 2);
            }
        }
        scanned = buf.len();
    }
    if kept < buf.len() {
        on_line(&buf[kept..]);
        if retain
            .as_mut()
            .is_some_and(|r| !r.keep(kept, &buf[kept..]))
        {
            buf.truncate(kept);
        }
    }
}

/// Ghi `input` vào stdin (nếu có), chờ tiến trình chính thoát tối đa `timeout`, trong lúc
/// đó vẫn đọc stdout/stderr để nó không nghẽn vì ống đầy.
///
/// Không chờ ống đóng rồi mới tính là xong: tiến trình cháu kế thừa ống có thể sống lâu
/// hơn tiến trình chính. Có job thì tắt cả cây ngay khi tiến trình chính thoát rồi đọc
/// nốt; không có job thì chờ ống đóng tới hết hạn của lượt và dùng phần đã đọc được.
/// Quá giờ hoặc bỏ future này giữa chừng thì `tree` bị bỏ theo (cần `kill_on_drop` để
/// tiến trình chính cũng tắt khi không có job).
pub async fn wait(
    child: Child,
    tree: ProcessTree,
    input: Vec<u8>,
    timeout: Duration,
) -> std::io::Result<Finished> {
    wait_with(child, tree, input, tokio::time::sleep(timeout), None, |_| {}).await
}

/// Như [`wait`] cho CLI in sự kiện NDJSON: `on_line` được gọi cho từng dòng stdout ngay khi
/// đọc được, còn stdout trong kết quả chỉ giữ sự kiện `init`/`result` và các dòng không phải
/// sự kiện (tối đa cỡ [`KEEP_OTHER_BYTES`]). `on_line` phải nhanh: nó chạy xen với việc đọc ống.
pub async fn wait_lines(
    child: Child,
    tree: ProcessTree,
    input: Vec<u8>,
    timeout: impl Future<Output = ()>,
    on_line: impl FnMut(&[u8]),
) -> std::io::Result<Finished> {
    let retain = Some(Retain::new(KEEP_OTHER_BYTES));
    wait_with(child, tree, input, timeout, retain, on_line).await
}

async fn wait_with(
    mut child: Child,
    mut tree: ProcessTree,
    input: Vec<u8>,
    timeout: impl Future<Output = ()>,
    retain: Option<Retain>,
    on_line: impl FnMut(&[u8]),
) -> std::io::Result<Finished> {
    tokio::pin!(timeout);
    let (stdin, stdout, stderr) = (child.stdin.take(), child.stdout.take(), child.stderr.take());
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let mut pipes = Box::pin(async {
        let feed = async move {
            if let Some(mut stdin) = stdin {
                // Lệnh có thể thoát trước khi đọc hết lời nhắc; lỗi đó hiện ở kết quả.
                let _ = stdin.write_all(&input).await;
            }
        };
        tokio::join!(
            feed,
            drain(stdout, &mut out, retain, on_line),
            drain(stderr, &mut err, None, |_| {})
        );
    });
    let mut closed = false;
    let status = loop {
        tokio::select! {
            status = child.wait() => break Some(status),
            _ = &mut pipes, if !closed => closed = true,
            _ = &mut timeout => break None,
        }
    };
    // Đọc trước khi đóng job.
    let memory_note = tree.memory_limit_note();
    let Some(status) = status else {
        return Ok(Finished {
            output: None,
            memory_note,
        });
    };
    let status = status?;
    let has_job = tree.has_job();
    drop(tree);
    if !closed {
        if has_job {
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

    /// Một Job Object và cổng nhận thông báo của nó. Handle không kế thừa được, nên chỉ
    /// Hub giữ job: đóng handle (kể cả khi Hub chết) là Windows tắt cả cây.
    /// `handle` khai báo trước để đóng trước `port`.
    pub(super) struct Job {
        pub(super) handle: OwnedHandle,
        /// Có khi đặt trần bộ nhớ hoặc bật debug log và nối được cổng.
        port: Option<Arc<OwnedHandle>>,
        /// Có luồng `watch` đang đọc cổng: thông báo chạm trần do luồng đó ghi lại.
        watching: bool,
        shared: Arc<Shared>,
        pub(super) limit_mb: Option<u64>,
    }

    /// Trạng thái chia sẻ giữa [`Job`] và luồng [`watch`].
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
            // SAFETY: tạo job không tên, thuộc tính mặc định; handle trả về thuộc về ta.
            let raw = unsafe { CreateJobObjectW(ptr::null(), ptr::null()) };
            if raw.is_null() {
                return Err(io::Error::last_os_error());
            }
            // SAFETY: `raw` hợp lệ và chưa ai khác sở hữu.
            let handle = unsafe { OwnedHandle::from_raw_handle(raw) };

            let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
            info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            if let Some(mb) = limit_mb {
                info.BasicLimitInformation.LimitFlags |= JOB_OBJECT_LIMIT_PROCESS_MEMORY;
                info.ProcessMemoryLimit =
                    usize::try_from(mb.saturating_mul(1024 * 1024)).unwrap_or(usize::MAX);
            }
            // SAFETY: `info` đúng kiểu và cỡ của lớp thông tin được đặt.
            check(unsafe {
                SetInformationJobObject(
                    handle.as_raw_handle(),
                    JobObjectExtendedLimitInformation,
                    (&raw const info).cast(),
                    size_of_val(&info) as u32,
                )
            })?;

            // Debug log: cần cổng để thấy từng tiến trình ngay khi nó được sinh ra.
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
                .ok_or_else(|| io::Error::other("tiến trình đã thoát"))?;
            // SAFETY: cả hai handle còn sống trong lúc gọi.
            check(unsafe { AssignProcessToJobObject(self.handle.as_raw_handle(), process) })
        }

        /// Đọc hết thông báo đang chờ, không chặn. Windows không cam đoan luôn gửi, nên
        /// `false` không chắc là chưa chạm trần.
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
                // SAFETY: ba biến ra hợp lệ; thời gian chờ 0.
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
        // SAFETY: mở tiến trình chỉ để đọc đường dẫn exe.
        let raw = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
        if raw.is_null() {
            return None;
        }
        // SAFETY: `raw` hợp lệ và chưa ai khác sở hữu.
        let proc = unsafe { OwnedHandle::from_raw_handle(raw) };
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        // SAFETY: `buf` đủ `len` phần tử `u16`.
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
            // SAFETY: `lparam` trỏ tới `State` sống suốt lời gọi `EnumWindows`.
            let state = unsafe { &mut *(lparam as *mut State) };
            // SAFETY: `hwnd` được `EnumWindows` truyền hợp lệ.
            if unsafe { IsWindowVisible(hwnd) } == 0 {
                return 1;
            }
            let mut pid = 0u32;
            // SAFETY: `pid` hợp lệ.
            unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
            if !state.wanted.contains(&pid) {
                return 1;
            }
            let mut cls = [0u16; 64];
            // SAFETY: `cls` đủ `cls.len()` phần tử `u16`.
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
        // SAFETY: `state` sống tới khi `EnumWindows` trả về.
        unsafe { EnumWindows(Some(visit), (&raw mut state) as LPARAM) };
        state.found
    }

    /// Luồng chẩn đoán (chỉ chạy khi bật debug log): đọc cổng của job, ghi log từng tiến
    /// trình ngay khi được sinh ra, rồi định kỳ xem tiến trình nào đang có cửa sổ console
    /// hiện trên màn hình. Cửa sổ nháy chỉ tồn tại vài chục ms nên không thể đợi cuối lượt.
    fn watch(port: &OwnedHandle, shared: &Shared) {
        const TICK: Duration = Duration::from_millis(50);
        let mut live: HashMap<u32, String> = HashMap::new();
        let mut flagged: HashSet<u32> = HashSet::new();
        while !shared.stop.load(Ordering::Relaxed) {
            let (mut message, mut key, mut overlapped) = (0u32, 0usize, ptr::null_mut());
            // SAFETY: ba biến ra hợp lệ; chờ tối đa 50 ms để còn kiểm tra cờ dừng.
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
                // Với các thông báo của job, `overlapped` mang PID chứ không phải con trỏ.
                let pid = overlapped as usize as u32;
                match message {
                    JOB_OBJECT_MSG_NEW_PROCESS => {
                        let name = process_image_name(pid).unwrap_or_else(|| "<đã thoát>".into());
                        tracing::debug!(pid, %name, "tiến trình mới trong job");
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
                        tracing::debug!(pid, name, "tiến trình đang có cửa sổ console hiện trên màn hình");
                    }
                }
            }
        }
    }

    fn notify_port(job: &OwnedHandle) -> io::Result<OwnedHandle> {
        // SAFETY: tạo cổng mới, không gắn file nào.
        let raw = unsafe { CreateIoCompletionPort(INVALID_HANDLE_VALUE, ptr::null_mut(), 0, 1) };
        if raw.is_null() {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: `raw` hợp lệ và chưa ai khác sở hữu.
        let port = unsafe { OwnedHandle::from_raw_handle(raw) };
        let link = JOBOBJECT_ASSOCIATE_COMPLETION_PORT {
            CompletionKey: ptr::null_mut(),
            CompletionPort: port.as_raw_handle(),
        };
        // SAFETY: `link` đúng kiểu và cỡ của lớp thông tin được đặt.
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

    /// Cho chạy một tiến trình vừa tạo ở trạng thái treo. `std` không đưa ra handle của
    /// luồng chính nên phải tìm luồng theo pid.
    fn resume(pid: u32) -> io::Result<()> {
        // SAFETY: chụp danh sách luồng; handle trả về thuộc về ta.
        let raw = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0) };
        if raw == INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: `raw` hợp lệ và chưa ai khác sở hữu.
        let snapshot = unsafe { OwnedHandle::from_raw_handle(raw) };
        let mut entry = THREADENTRY32 {
            dwSize: size_of::<THREADENTRY32>() as u32,
            ..Default::default()
        };
        let mut resumed = false;
        // SAFETY: `entry.dwSize` đã đặt đúng.
        let mut more = unsafe { Thread32First(snapshot.as_raw_handle(), &mut entry) };
        while more != 0 {
            if entry.th32OwnerProcessID == pid {
                // SAFETY: mở luồng theo id; handle trả về (nếu có) thuộc về ta.
                let thread = unsafe { OpenThread(THREAD_SUSPEND_RESUME, 0, entry.th32ThreadID) };
                if !thread.is_null() {
                    // SAFETY: `thread` hợp lệ và chưa ai khác sở hữu.
                    let thread = unsafe { OwnedHandle::from_raw_handle(thread) };
                    // SAFETY: handle có quyền THREAD_SUSPEND_RESUME.
                    let before = unsafe { ResumeThread(thread.as_raw_handle()) };
                    resumed |= before != u32::MAX && before > 0;
                }
            }
            // SAFETY: như trên.
            more = unsafe { Thread32Next(snapshot.as_raw_handle(), &mut entry) };
        }
        if resumed {
            Ok(())
        } else {
            Err(io::Error::other("không tìm được luồng đang treo"))
        }
    }

    /// Tạo tiến trình ở trạng thái treo, gán vào job rồi mới cho chạy: tiến trình con
    /// nó mở (shim `.cmd`, node…) chắc chắn nằm trong job, không có khe hở giữa lúc
    /// mở và lúc gán.
    pub(super) fn spawn(
        cmd: &mut Command,
        limit_mb: Option<u64>,
    ) -> io::Result<(Child, ProcessTree)> {
        let job = Job::new(limit_mb)
            .inspect_err(|e| tracing::warn!("không tạo được Job Object, chạy không job: {e}"))
            .ok();
        if let Some(job) = job {
            cmd.creation_flags(CREATE_NO_WINDOW | CREATE_SUSPENDED);
            let mut child = cmd.spawn()?;
            let assigned = job
                .assign(&child)
                .inspect_err(|e| tracing::warn!("không gán được tiến trình vào Job Object: {e}"))
                .is_ok();
            let started = match child.id() {
                Some(pid) => resume(pid),
                None => Err(io::Error::other("tiến trình đã thoát")),
            };
            match started {
                Ok(()) => {
                    let job = assigned.then_some(job);
                    return Ok((child, ProcessTree { job }));
                }
                // Tiến trình còn treo, chưa chạy lệnh nào: bỏ đi và mở lại như thường.
                Err(e) => {
                    tracing::warn!("không cho tiến trình chạy tiếp được, mở lại không job: {e}");
                    let _ = child.start_kill();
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
        // Hai mảnh: dòng thứ hai bị cắt giữa hai lần đọc, dòng cuối không có `\n`.
        let pipe = AsyncReadExt::chain(&b"mot\nha"[..], &b"i\n\nba"[..]);
        let (mut buf, mut lines) = (Vec::new(), Vec::new());
        drain(Some(pipe), &mut buf, None, |l| {
            lines.push(String::from_utf8_lossy(l).into_owned())
        })
        .await;
        assert_eq!(lines, ["mot", "hai", "", "ba"]);
        assert_eq!(buf, b"mot\nhai\n\nba");
    }

    /// Đọc `input` theo từng mẩu `step` byte; trả về phần giữ lại và số dòng đã báo.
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
            assert_eq!(retained(input.as_bytes(), step, 1000).await, (want.into(), 10));
        }
        // Dạng `json` cũ giữ nguyên: một object, một mảng, envelope một dòng hay nhiều dòng
        // (kể cả phần tử lồng bên trong trông giống sự kiện).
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
            // Chỉ dọn một lần mỗi mẩu đọc nên vẫn còn trong khoảng hai lần trần.
            assert!(out.len() < 300, "{}", out.len());
            assert!(out.starts_with("loi dau tien\n{\"event\":\"init\"}\n"), "{out}");
            assert!(out.ends_with("log 1999\n{\"type\":\"result\"}\n"), "{out}");
            assert!(!out.contains("\"user\""));
        }
        // Một dòng thường dài hơn trần (mảng `json` cũ) vẫn giữ trọn.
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
            // SAFETY: `info` đúng kiểu và cỡ của lớp thông tin được hỏi.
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

        /// Pid các tiến trình đang nằm trong job (tối đa 16).
        fn pids(job: &win::Job) -> Vec<u32> {
            #[repr(C)]
            struct List {
                head: JOBOBJECT_BASIC_PROCESS_ID_LIST,
                rest: [usize; 15],
            }
            // SAFETY: chỉ gồm số nguyên, toàn 0 là giá trị hợp lệ.
            let mut list: List = unsafe { std::mem::zeroed() };
            // SAFETY: bộ đệm đủ cho 16 pid.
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
            // SAFETY: Windows vừa ghi `n` pid liên tiếp từ `ProcessIdList`.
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

        /// Không có job (tạo hay gán hỏng) mà tiến trình cháu giữ ống: chờ tới hết hạn
        /// rồi vẫn trả phần đã đọc, không báo quá giờ.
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
            let out = done.output.expect("tiến trình chính đã thoát");
            assert!(out.status.success());
            assert!(String::from_utf8_lossy(&out.stdout).contains("truoc"));
        }

        /// Nhiều hơn bộ đệm của ống ở cả stdin lẫn stdout: không được nghẽn.
        #[tokio::test]
        async fn large_input_and_output_do_not_deadlock() {
            let mut cmd = Command::new("cmd");
            cmd.args(["/c", "findstr x"])
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .kill_on_drop(true);
            let (child, tree) = win::spawn(&mut cmd, Some(512)).unwrap();
            let input = "xxxxxxxxxxxxxxxx\r\n".repeat(50_000).into_bytes();
            let len = input.len();
            let done = wait(child, tree, input, Duration::from_secs(60))
                .await
                .unwrap();
            assert_eq!(done.output.expect("không quá giờ").stdout.len(), len);
        }

        #[tokio::test]
        async fn spawned_process_runs_and_keeps_its_output() {
            let mut cmd = Command::new("cmd");
            cmd.args(["/c", "echo xin chao"]).stdout(Stdio::piped());
            let (child, mut tree) = win::spawn(&mut cmd, Some(512)).unwrap();
            assert!(tree.job.is_some());
            let out = tokio::time::timeout(Duration::from_secs(20), child.wait_with_output())
                .await
                .expect("tiến trình phải được cho chạy tiếp")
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
            // Không đặt kill_on_drop: chỉ job được phép tắt cây này.
            let (child, tree) = win::spawn(&mut cmd, None).unwrap();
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
                    // SAFETY: mở tiến trình theo pid, chỉ để chờ nó thoát.
                    let h = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, *pid) };
                    assert!(!h.is_null(), "không mở được pid {pid}");
                    // SAFETY: `h` hợp lệ và chưa ai khác sở hữu.
                    unsafe { OwnedHandle::from_raw_handle(h) }
                })
                .collect();
            drop(tree);
            for h in &handles {
                // SAFETY: handle có quyền SYNCHRONIZE.
                let waited = unsafe { WaitForSingleObject(h.as_raw_handle(), 5000) };
                assert_eq!(
                    waited, WAIT_OBJECT_0,
                    "còn tiến trình sống sau khi đóng job"
                );
            }
        }

        /// Xin một mảng lớn hơn trần: Windows từ chối nên không có bộ nhớ nào bị chiếm.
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
            let (child, mut tree): (_, ProcessTree) = win::spawn(&mut cmd, Some(300)).unwrap();
            let out = tokio::time::timeout(Duration::from_secs(60), child.wait_with_output())
                .await
                .unwrap()
                .unwrap();
            assert!(!out.status.success(), "{out:?}");
            let note = tree.memory_limit_note().expect("phải nhận ra chạm trần");
            assert!(note.contains("300 MB"), "{note}");
        }
    }
}
