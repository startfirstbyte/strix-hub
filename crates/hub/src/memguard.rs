//! Canh RAM trống (#22). RAM vật lý còn trống xuống dưới ngưỡng thì vòng agent và vòng
//! thư ký không mở lượt mới: lượt đang chạy vẫn tiếp tục, tin và yêu cầu được giữ, không
//! tính là lượt hỏng. RAM hồi quá ngưỡng cộng [`RESUME_MARGIN_PCT`] thì tự chạy lại (hai
//! ngưỡng khác nhau để không bật tắt liên tục).
//!
//! Chỉ đọc được RAM trên Windows; hệ khác luôn coi là đủ.

use std::collections::HashSet;

use serde::Serialize;

use crate::hub::{Hub, member_by_id};

/// Biến đặt ngưỡng tạm dừng, tính bằng % RAM trống; `off` hoặc `0` là không canh.
pub const MIN_FREE_ENV: &str = "STRIX_MEM_MIN_FREE_PCT";
pub const DEFAULT_MIN_FREE_PCT: u8 = 15;
/// Chạy lại khi RAM trống đạt ngưỡng tạm dừng cộng chừng này (%).
pub const RESUME_MARGIN_PCT: u8 = 5;
/// Ngưỡng cao nhất nhận từ biến môi trường, để ngưỡng chạy lại còn đạt tới được.
const MAX_MIN_FREE_PCT: u8 = 90;

/// RAM vật lý của máy, tính bằng byte.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MemoryStatus {
    pub available: u64,
    pub total: u64,
}

impl MemoryStatus {
    fn below(self, pct: u8) -> bool {
        u128::from(self.available) * 100 < u128::from(self.total) * u128::from(pct)
    }

    fn free_percent(self) -> u8 {
        (u128::from(self.available) * 100 / u128::from(self.total.max(1))).min(100) as u8
    }
}

/// Đang tạm dừng vì thiếu RAM (cho giao diện).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct MemoryPause {
    pub free_percent: u8,
    pub resume_percent: u8,
}

type Reader = Box<dyn Fn() -> Option<MemoryStatus> + Send>;

/// Trạng thái canh RAM, dùng chung cho vòng agent và vòng thư ký.
pub struct MemoryGuard {
    /// `None` là không canh.
    min_free_pct: Option<u8>,
    read: Reader,
    paused: Option<MemoryPause>,
    /// Phòng đã được báo tạm dừng trong đợt này, để mỗi phòng chỉ một dòng.
    told: HashSet<i64>,
}

impl MemoryGuard {
    /// Canh với ngưỡng `min_free_pct` (%), đọc RAM bằng `read`. `read` trả `None` (không
    /// đọc được) thì coi là đủ RAM.
    pub fn new(
        min_free_pct: Option<u8>,
        read: impl Fn() -> Option<MemoryStatus> + Send + 'static,
    ) -> Self {
        Self {
            min_free_pct,
            read: Box::new(read),
            paused: None,
            told: HashSet::new(),
        }
    }

    /// Không canh.
    pub fn off() -> Self {
        Self::new(None, || None)
    }

    /// Canh RAM thật của máy với ngưỡng lấy từ [`MIN_FREE_ENV`].
    pub fn from_env() -> Self {
        let min = parse_min_free(std::env::var(MIN_FREE_ENV).ok().as_deref());
        Self::new(min, read_memory)
    }

    /// Đọc RAM và cập nhật trạng thái. Trả true nếu vừa hết tạm dừng.
    fn refresh(&mut self) -> bool {
        let was_paused = self.paused.is_some();
        self.paused = self.min_free_pct.and_then(|min| {
            let m = (self.read)().filter(|m| m.total > 0)?;
            let resume = min.saturating_add(RESUME_MARGIN_PCT);
            m.below(if was_paused { resume } else { min })
                .then(|| MemoryPause {
                    free_percent: m.free_percent(),
                    resume_percent: resume,
                })
        });
        was_paused && self.paused.is_none()
    }
}

/// Đọc giá trị của [`MIN_FREE_ENV`]; `None` là không canh.
fn parse_min_free(value: Option<&str>) -> Option<u8> {
    let v = value.map(str::trim).unwrap_or("");
    if v.is_empty() {
        return Some(DEFAULT_MIN_FREE_PCT);
    }
    if v.eq_ignore_ascii_case("off") {
        return None;
    }
    match v.parse::<u8>() {
        Ok(0) => None,
        Ok(pct) if pct <= MAX_MIN_FREE_PCT => Some(pct),
        _ => {
            tracing::warn!(
                "{MIN_FREE_ENV}={v} không phải số từ 0 tới {MAX_MIN_FREE_PCT}; dùng mặc định {DEFAULT_MIN_FREE_PCT}"
            );
            Some(DEFAULT_MIN_FREE_PCT)
        }
    }
}

/// RAM vật lý còn trống và tổng của máy.
#[cfg(windows)]
pub fn read_memory() -> Option<MemoryStatus> {
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};

    // SAFETY: MEMORYSTATUSEX chỉ gồm số nguyên nên toàn số 0 là hợp lệ; `dwLength` được
    // đặt đúng cỡ trước khi gọi và con trỏ trỏ tới biến cục bộ còn sống.
    unsafe {
        let mut s: MEMORYSTATUSEX = std::mem::zeroed();
        s.dwLength = std::mem::size_of::<MEMORYSTATUSEX>() as u32;
        (GlobalMemoryStatusEx(&mut s) != 0).then_some(MemoryStatus {
            available: s.ullAvailPhys,
            total: s.ullTotalPhys,
        })
    }
}

/// Hệ khác Windows: không đọc, coi là đủ RAM.
#[cfg(not(windows))]
pub fn read_memory() -> Option<MemoryStatus> {
    None
}

impl Hub {
    /// Đặt bộ canh RAM. `Hub::new` mặc định không canh; `serve` bật bằng
    /// [`MemoryGuard::from_env`].
    pub fn guard_memory(&self, guard: MemoryGuard) {
        *self.memory.lock().expect("memory guard") = guard;
    }

    /// Đang tạm dừng vì thiếu RAM thì trả số liệu của lần đọc gần nhất.
    pub fn memory_pause(&self) -> Option<MemoryPause> {
        self.memory.lock().expect("memory guard").paused
    }

    /// Đọc RAM; true là không được mở lượt mới. Vừa hồi thì báo một dòng vào các phòng
    /// đã được báo tạm dừng. Chỉ ghi dòng sự kiện, không đánh thức ai.
    pub(crate) fn memory_low(&self) -> bool {
        let mut guard = self.memory.lock().expect("memory guard");
        if guard.refresh() {
            tracing::info!("RAM đã hồi, mở lượt trở lại");
            for room in guard.told.drain() {
                if let Err(e) = self.event(
                    room,
                    "RAM đã hồi: Strix đánh thức agent và thư ký trở lại.",
                ) {
                    tracing::warn!("báo RAM đã hồi: {e}");
                }
            }
        }
        guard.paused.is_some()
    }

    /// Phòng có agent hoặc thư ký đang phải chờ vì thiếu RAM: báo một dòng, mỗi đợt một lần.
    pub(crate) fn note_memory_hold(&self, room_id: i64) {
        let mut guard = self.memory.lock().expect("memory guard");
        let Some(p) = guard.paused else {
            return;
        };
        if !guard.told.insert(room_id) {
            return;
        }
        let text = format!(
            "Máy còn ít RAM trống ({}%): Strix tạm dừng mở lượt mới cho agent và thư ký. Lượt đang chạy vẫn tiếp tục, tin được giữ; tự chạy lại khi RAM trống từ {}%.",
            p.free_percent, p.resume_percent
        );
        tracing::warn!("phòng {room_id}: {text}");
        if let Err(e) = self.event(room_id, &text) {
            guard.told.remove(&room_id);
            tracing::warn!("báo thiếu RAM: {e}");
        }
    }

    /// Như [`Hub::note_memory_hold`], cho phòng của một agent đang chờ chạy.
    pub(crate) fn note_memory_hold_for(&self, member_id: i64) {
        let room = member_by_id(&self.conn(), member_id).map(|m| m.room_id);
        match room {
            Ok(room) => self.note_memory_hold(room),
            Err(e) => tracing::warn!("báo thiếu RAM: {e}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::{
        path::{Path, PathBuf},
        sync::{
            Arc,
            atomic::{AtomicU64, AtomicUsize, Ordering},
        },
        time::Duration,
    };

    use tokio_util::sync::CancellationToken;

    use super::*;
    use crate::{
        agents::{AgentEngine, MAX_PARALLEL, Provider, TICK, agent_loop},
        db,
        runner::{EngineConfig, run_loop, write_mcp_config},
    };

    /// Máy giả có 100 đơn vị RAM; `free` chỉnh được trong lúc test.
    fn guard(min: Option<u8>, free: &Arc<AtomicU64>) -> MemoryGuard {
        let free = free.clone();
        MemoryGuard::new(min, move || {
            Some(MemoryStatus {
                available: free.load(Ordering::SeqCst),
                total: 100,
            })
        })
    }

    #[test]
    fn parses_threshold() {
        assert_eq!(parse_min_free(None), Some(15));
        assert_eq!(parse_min_free(Some("  ")), Some(15));
        assert_eq!(parse_min_free(Some("25")), Some(25));
        assert_eq!(parse_min_free(Some("OFF")), None);
        assert_eq!(parse_min_free(Some("0")), None);
        assert_eq!(parse_min_free(Some("95")), Some(15));
        assert_eq!(parse_min_free(Some("nhiều")), Some(15));
    }

    #[test]
    fn pauses_below_threshold_and_resumes_with_margin() {
        let free = Arc::new(AtomicU64::new(15));
        let mut g = guard(Some(15), &free);
        let mut step = |v: u64| {
            free.store(v, Ordering::SeqCst);
            let resumed = g.refresh();
            (g.paused.is_some(), resumed)
        };
        assert_eq!(step(15), (false, false));
        assert_eq!(step(14), (true, false));
        // Giữa hai ngưỡng: vẫn tạm dừng.
        assert_eq!(step(19), (true, false));
        assert_eq!(step(20), (false, true));
        // Giữa hai ngưỡng khi đang chạy: vẫn chạy.
        assert_eq!(step(16), (false, false));
    }

    #[test]
    fn disabled_or_unreadable_never_pauses() {
        let free = Arc::new(AtomicU64::new(1));
        let mut g = guard(None, &free);
        g.refresh();
        assert!(g.paused.is_none());
        let mut g = MemoryGuard::new(Some(15), || None);
        g.refresh();
        assert!(g.paused.is_none());
    }

    #[test]
    fn rooms_are_told_once_per_pause_without_waking_anyone() {
        let hub = Hub::new(db::open_in_memory().unwrap(), "http://127.0.0.1:7777");
        let busy = hub.create_room("A", "", None, "review").unwrap();
        let quiet = hub.create_room("B", "", None, "review").unwrap();
        let count = |code: &str, start: &str| {
            hub.messages(code, 0)
                .unwrap()
                .iter()
                .filter(|m| m.kind == "event" && m.body.starts_with(start))
                .count()
        };
        let free = Arc::new(AtomicU64::new(5));
        hub.guard_memory(guard(Some(15), &free));
        for round in 1..=2 {
            free.store(5, Ordering::SeqCst);
            assert!(hub.memory_low());
            hub.note_memory_hold(busy.id);
            hub.note_memory_hold(busy.id);
            assert_eq!(count(&busy.code, "Máy còn ít RAM"), round);
            assert_eq!(
                hub.memory_pause(),
                Some(MemoryPause {
                    free_percent: 5,
                    resume_percent: 20
                })
            );
            free.store(50, Ordering::SeqCst);
            assert!(!hub.memory_low());
            assert!(!hub.memory_low());
            // Hết tạm dừng thì không báo thêm.
            hub.note_memory_hold(busy.id);
            assert_eq!(count(&busy.code, "Máy còn ít RAM"), round);
            assert_eq!(count(&busy.code, "RAM đã hồi"), round);
        }
        assert_eq!(count(&quiet.code, "Máy còn ít RAM"), 0);
        assert_eq!(count(&quiet.code, "RAM đã hồi"), 0);
        let inbox: i64 = hub
            .conn()
            .query_row("SELECT count(*) FROM inbox", [], |r| r.get(0))
            .unwrap();
        assert_eq!(inbox, 0);
    }

    /// Lệnh giả thay claude: mỗi lần chạy tạo thư mục `run<n>` (ghi lời nhắc vào đó), chờ
    /// tới khi có file `go` rồi báo thành công.
    fn gated_cli(dir: &Path) -> PathBuf {
        #[cfg(windows)]
        let (name, body) = (
            "claude.cmd",
            [
                "@echo off",
                "set n=0",
                ":next",
                "set /a n+=1",
                "mkdir \"%~dp0run%n%\" 2>nul || goto next",
                "\"%SystemRoot%\\System32\\sort.exe\" > \"%~dp0run%n%\\prompt\"",
                ":cho",
                "if exist \"%~dp0go\" goto xong",
                "\"%SystemRoot%\\System32\\ping.exe\" -n 2 127.0.0.1 >nul",
                "goto cho",
                ":xong",
                "echo {\"is_error\":false,\"result\":\"ok\"}",
                "",
            ]
            .join("\r\n"),
        );
        #[cfg(not(windows))]
        let (name, body) = (
            "claude",
            [
                "#!/bin/sh",
                "d=$(dirname \"$0\")",
                "n=1",
                "while ! mkdir \"$d/run$n\" 2>/dev/null; do n=$((n+1)); done",
                "cat > \"$d/run$n/prompt\"",
                "while [ ! -f \"$d/go\" ]; do sleep 0.1; done",
                "echo '{\"is_error\":false,\"result\":\"ok\"}'",
                "",
            ]
            .join("\n"),
        );
        let path = dir.join(name);
        std::fs::write(&path, body).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        path
    }

    /// Lời nhắc của các lần lệnh giả đã chạy.
    fn runs(dir: &Path) -> Vec<String> {
        (1..)
            .map(|n| dir.join(format!("run{n}")))
            .take_while(|p| p.is_dir())
            .map(|p| String::from_utf8_lossy(&std::fs::read(p.join("prompt")).unwrap_or_default()).into())
            .collect()
    }

    /// Mỗi phòng đúng một lần chạy (lời nhắc có mã phòng).
    fn assert_ran_once_each(dir: &Path, codes: &[String]) {
        let prompts = runs(dir);
        assert_eq!(prompts.len(), codes.len());
        for code in codes {
            let n = prompts.iter().filter(|p| p.contains(code.as_str())).count();
            assert_eq!(n, 1, "phòng {code}");
        }
    }

    fn lines(hub: &Hub, code: &str, part: &str) -> usize {
        hub.messages(code, 0)
            .unwrap()
            .iter()
            .filter(|m| m.body.contains(part))
            .count()
    }

    /// Chờ rộng tay: máy đang bận mở tiến trình có thể chậm.
    async fn wait_for(what: &str, mut f: impl FnMut() -> bool) {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(90);
        while !f() {
            assert!(tokio::time::Instant::now() < deadline, "hết giờ chờ: {what}");
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    // Runtime một luồng (mặc định của `tokio::test`): vòng agent xếp xong cả đợt lượt rồi
    // lượt đầu tiên mới chạy, nên chắc chắn có lượt đang chờ chỗ khi RAM tụt.
    #[tokio::test]
    async fn queued_agent_turns_are_put_back_when_memory_drops() {
        let dir = tempfile::tempdir().unwrap();
        let hub = Arc::new(Hub::new(
            db::open_in_memory().unwrap(),
            "http://127.0.0.1:7777",
        ));
        let free = Arc::new(AtomicU64::new(50));
        hub.guard_memory(guard(Some(15), &free));
        let total = MAX_PARALLEL + 2;
        let codes: Vec<String> = (0..total)
            .map(|_| {
                let room = hub
                    .create_room("", "việc", Some(dir.path().to_str().unwrap()), "auto")
                    .unwrap();
                hub.launch_agent(&room.code, Provider::Claude, "Coder", None, None)
                    .unwrap();
                hub.post_user(&room.code, "@Coder làm đi").unwrap();
                room.code
            })
            .collect();
        // Không có id phiên thì Strix không tìm transcript trong `~/.claude`.
        hub.conn()
            .execute("UPDATE members SET cli_session_id = NULL", [])
            .unwrap();
        let claude_mcp = dir.path().join("mcp.json");
        write_mcp_config(&claude_mcp, 7777, "tok").unwrap();
        let ct = CancellationToken::new();
        tokio::spawn(agent_loop(
            hub.clone(),
            AgentEngine {
                claude: Some(gated_cli(dir.path())),
                antigravity: None,
                claude_mcp,
                timeout: Duration::from_secs(300),
            },
            ct.clone(),
        ));
        wait_for("đủ lượt chạy", || runs(dir.path()).len() == MAX_PARALLEL).await;
        assert_eq!(hub.agent_runs.lock().unwrap().len(), total, "có lượt đang chờ chỗ");

        free.store(5, Ordering::SeqCst);
        std::fs::write(dir.path().join("go"), "").unwrap();
        let held = || {
            codes
                .iter()
                .filter(|c| lines(&hub, c, "Máy còn ít RAM") == 1)
                .count()
        };
        let idle = || {
            codes
                .iter()
                .all(|c| hub.members(c).unwrap().iter().all(|m| m.status == "waiting"))
        };
        // Chỉ báo được khi lượt bị bỏ đã rời danh sách đang chạy của vòng agent.
        wait_for("lượt chờ chỗ được trả về hàng chờ", || {
            held() == total - MAX_PARALLEL && idle()
        })
        .await;
        assert!(hub.agent_runs.lock().unwrap().is_empty());
        assert_eq!(runs(dir.path()).len(), MAX_PARALLEL);
        assert_eq!(hub.agents_with_work().unwrap().len(), total - MAX_PARALLEL);

        free.store(50, Ordering::SeqCst);
        wait_for("lượt bị giữ được chạy", || {
            runs(dir.path()).len() == total && idle() && hub.agent_runs.lock().unwrap().is_empty()
        })
        .await;
        // Thêm vài nhịp: không ai chạy lần nữa.
        tokio::time::sleep(TICK * 2 + Duration::from_millis(500)).await;
        assert_ran_once_each(dir.path(), &codes);
        assert!(hub.agents_with_work().unwrap().is_empty());
        for code in &codes {
            assert_eq!(lines(&hub, code, "chưa chạy được"), 0);
            assert!(hub.members(code).unwrap().iter().all(|m| m.wake_error.is_none()));
        }
        ct.cancel();
    }

    #[tokio::test]
    async fn queued_secretary_turns_are_put_back_when_memory_drops() {
        let dir = tempfile::tempdir().unwrap();
        let hub = Arc::new(Hub::new(
            db::open_in_memory().unwrap(),
            "http://127.0.0.1:7777",
        ));
        let free = Arc::new(AtomicU64::new(50));
        let reads = Arc::new(AtomicUsize::new(0));
        let (level, count) = (free.clone(), reads.clone());
        hub.guard_memory(MemoryGuard::new(Some(15), move || {
            count.fetch_add(1, Ordering::SeqCst);
            Some(MemoryStatus {
                available: level.load(Ordering::SeqCst),
                total: 100,
            })
        }));
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        hub.enable_secretary(tx);
        let mut cfg = EngineConfig::new(gated_cli(dir.path()), dir.path().join("mcp.json"));
        cfg.timeout = Duration::from_secs(300);
        // Lệnh giả không trả lời yêu cầu: đặt thật dài để phòng đã chạy không tự chạy lại.
        cfg.debounce = Duration::from_secs(3600);
        let parallel = cfg.max_parallel;
        let total = parallel + 2;
        let codes: Vec<String> = (0..total)
            .map(|_| {
                let room = hub.create_room("", "việc thử", None, "review").unwrap();
                hub.ask(&room.code, "tóm tắt giúp mình").unwrap();
                room.code
            })
            .collect();
        let ct = CancellationToken::new();
        tokio::spawn(run_loop(hub.clone(), cfg, rx, ct.clone()));
        // Mỗi phòng đọc RAM một lần trước khi xếp lượt, mỗi lượt được chỗ đọc thêm một lần:
        // đủ chừng này là mọi phòng đã xếp lượt.
        wait_for("mọi phòng đã xếp lượt", || {
            reads.load(Ordering::SeqCst) >= total + parallel && runs(dir.path()).len() == parallel
        })
        .await;

        free.store(5, Ordering::SeqCst);
        std::fs::write(dir.path().join("go"), "").unwrap();
        wait_for("lượt chờ chỗ được trả về hàng chờ", || {
            codes
                .iter()
                .filter(|c| lines(&hub, c, "Máy còn ít RAM") == 1)
                .count()
                == total - parallel
        })
        .await;
        assert_eq!(runs(dir.path()).len(), parallel);

        free.store(50, Ordering::SeqCst);
        wait_for("phòng bị giữ được chạy", || runs(dir.path()).len() == total).await;
        tokio::time::sleep(TICK * 2 + Duration::from_millis(500)).await;
        assert_ran_once_each(dir.path(), &codes);
        for code in &codes {
            assert_eq!(lines(&hub, code, "Thư ký chưa chạy được"), 0);
        }
        ct.cancel();
    }

    #[cfg(windows)]
    #[test]
    fn reads_physical_memory_on_windows() {
        let m = read_memory().expect("đọc được RAM");
        assert!(m.total > 0 && m.available <= m.total, "{m:?}");
    }
}
