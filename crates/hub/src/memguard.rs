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
    use std::sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    };

    use super::*;
    use crate::db;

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

    #[cfg(windows)]
    #[test]
    fn reads_physical_memory_on_windows() {
        let m = read_memory().expect("đọc được RAM");
        assert!(m.total > 0 && m.available <= m.total, "{m:?}");
    }
}
