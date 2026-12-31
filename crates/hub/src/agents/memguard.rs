//! Guard available physical RAM (#22). Below the low-memory threshold, the agent runner stops
//! starting new turns. Running turns continue and messages and requests remain queued.
//! The runner resumes at the threshold plus [`RESUME_MARGIN_PCT`] to avoid repeated toggling.
//!
//! RAM checks run on Windows. Other platforms always report enough available memory.

use std::collections::HashSet;

use serde::Serialize;

use crate::hub::{Hub, member_by_id};

/// Set the pause threshold, calculated as the % of free RAM; `off` or `0` is unlocked.
pub(crate) const MIN_FREE_ENV: &str = "STRIX_MEM_MIN_FREE_PCT";
pub(crate) const DEFAULT_MIN_FREE_PCT: u8 = 15;
/// Run when the empty RAM reaches this plus stop (%).
pub(crate) const RESUME_MARGIN_PCT: u8 = 5;
/// The highest intensity received from the environmental variable, so that the running threshold can still be reached.
const MAX_MIN_FREE_PCT: u8 = 90;

/// Physical RAM of the computer, computed in bytes.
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

/// Pausing for lack of RAM.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub(crate) struct MemoryPause {
    pub(crate) free_percent: u8,
    pub(crate) resume_percent: u8,
}

type Reader = Box<dyn Fn() -> Option<MemoryStatus> + Send>;

/// The state of the agent's RAM.
pub struct MemoryGuard {
    /// `None` is not a guard.
    min_free_pct: Option<u8>,
    read: Reader,
    paused: Option<MemoryPause>,
    /// The room was called off during this phase, so that each room was limited to one line.
    told: HashSet<i64>,
}

impl MemoryGuard {
    /// Watch with `min_free_pct` (%), read RAM with `read`. `read` pays `None` (no)
    /// That's enough RAM.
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

    /// Not on guard.
    pub(crate) fn off() -> Self {
        Self::new(None, || None)
    }

    /// Watch the actual RAM of the machine with the threshold taken from [`MIN_FREE_ENV`].
    pub(crate) fn from_env() -> Self {
        let min = parse_min_free(std::env::var(MIN_FREE_ENV).ok().as_deref());
        Self::new(min, read_memory)
    }

    /// Read the RAM and update the status.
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

/// Read the value of [`MIN_FREE_ENV`]; `None` is untrustworthy.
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
                "{MIN_FREE_ENV}={v} is outside the range 0 to {MAX_MIN_FREE_PCT}. Using the default {DEFAULT_MIN_FREE_PCT}"
            );
            Some(DEFAULT_MIN_FREE_PCT)
        }
    }
}

/// The physical RAM is empty and the total of the machine.
#[cfg(windows)]
pub(crate) fn read_memory() -> Option<MemoryStatus> {
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};

    // SAFETY: MEMORYSTATUSEX consists only of integers so the integer 0 is valid; `dwLength` is set
    // to the correct size before calling and the pointer points to the live local variable.
    unsafe {
        let mut s: MEMORYSTATUSEX = std::mem::zeroed();
        s.dwLength = std::mem::size_of::<MEMORYSTATUSEX>() as u32;
        (GlobalMemoryStatusEx(&mut s) != 0).then_some(MemoryStatus {
            available: s.ullAvailPhys,
            total: s.ullTotalPhys,
        })
    }
}

/// Another Windows system: not read, consider enough RAM.
#[cfg(not(windows))]
pub(crate) fn read_memory() -> Option<MemoryStatus> {
    None
}

impl Hub {
    /// Set the RAM monitor. `Hub::new` is default; `serve` is enabled by
    /// [`MemoryGuard::from_env`].
    pub fn guard_memory(&self, guard: MemoryGuard) {
        *crate::lock_or_recover(&self.memory, "memory_guard") = guard;
    }

    /// Pausing for lack of RAM returns the most recent reading.
    pub(crate) fn memory_pause(&self) -> Option<MemoryPause> {
        crate::lock_or_recover(&self.memory, "memory_guard").paused
    }

    /// Read the RAM; true is not to open the new turn.
    /// I've been suspended. Just recording the events, not waking anyone.
    pub(crate) fn memory_low(&self) -> bool {
        let mut guard = crate::lock_or_recover(&self.memory, "memory_guard");
        if guard.refresh() {
            tracing::info!("Available memory recovered. Resuming agent turns");
            for room in guard.told.drain() {
                if let Err(e) = self.event(
                    room,
                    "Available memory recovered. Strix resumed waking agents.",
                ) {
                    tracing::warn!("Could not post the memory recovery notice: {e}");
                }
            }
        }
        guard.paused.is_some()
    }

    /// The agent's room is waiting because of lack of RAM: report one line, one shot at a time.
    pub(crate) fn note_memory_hold(&self, room_id: i64) {
        let mut guard = crate::lock_or_recover(&self.memory, "memory_guard");
        let Some(p) = guard.paused else {
            return;
        };
        if !guard.told.insert(room_id) {
            return;
        }
        let text = format!(
            "Available memory is low ({}%). Strix paused new agent turns. Active turns continue and messages stay queued. Turns resume when available memory reaches {}%.",
            p.free_percent, p.resume_percent
        );
        tracing::warn!("Room {room_id}: {text}");
        if let Err(e) = self.event(room_id, &text) {
            guard.told.remove(&room_id);
            tracing::warn!("Could not post the low-memory notice: {e}");
        }
    }

    /// Like [`Hub::note_memory_hold`], for an agent's room waiting to run.
    pub(crate) fn note_memory_hold_for(&self, member_id: i64) {
        let room = member_by_id(&self.conn(), member_id).map(|m| m.room_id);
        match room {
            Ok(room) => self.note_memory_hold(room),
            Err(e) => tracing::warn!("Could not post the low-memory notice: {e}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::{
        path::{Path, PathBuf},
        sync::{
            Arc,
            atomic::{AtomicU64, Ordering},
        },
        time::Duration,
    };

    use tokio_util::sync::CancellationToken;

    use super::*;
    use crate::{
        agents::{AgentEngine, MAX_WRITE_TURNS, Provider, TICK, agent_loop},
        db,
        runner::write_mcp_config,
    };

    /// The computer has 100 units of RAM; `free` is adjusted during the test.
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
        assert_eq!(parse_min_free(Some("many")), Some(15));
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
        // Between two thresholds: still.
        assert_eq!(step(19), (true, false));
        assert_eq!(step(20), (false, true));
        // Between two thresholds when running: still running.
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
        let hub = Hub::new(db::open_in_memory().unwrap());
        let busy = hub.create_room("A", "", None, "review").unwrap();
        let quiet = hub.create_room("B", "", None, "review").unwrap();
        let count = |code: &str, start: &str| {
            hub.messages(code, 0)
                .unwrap()
                .iter()
                .filter(|m| m.kind == crate::hub::MessageKind::Event && m.body.starts_with(start))
                .count()
        };
        let free = Arc::new(AtomicU64::new(5));
        hub.guard_memory(guard(Some(15), &free));
        for round in 1..=2 {
            free.store(5, Ordering::SeqCst);
            assert!(hub.memory_low());
            hub.note_memory_hold(busy.id);
            hub.note_memory_hold(busy.id);
            assert_eq!(count(&busy.code, "Available memory is low"), round);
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
            // Stop and no more calls.
            hub.note_memory_hold(busy.id);
            assert_eq!(count(&busy.code, "Available memory is low"), round);
            assert_eq!(count(&busy.code, "Available memory recovered"), round);
        }
        assert_eq!(count(&quiet.code, "Available memory is low"), 0);
        assert_eq!(count(&quiet.code, "Available memory recovered"), 0);
        let inbox: i64 = hub
            .conn()
            .query_row("SELECT count(*) FROM inbox", [], |r| r.get(0))
            .unwrap();
        assert_eq!(inbox, 0);
    }

    /// False command instead of claude: every time you run the `run<n>` folder (remind it), wait
    /// until the `go` file is filed and declared successful.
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
                // The PID is unique, so no retry loop can skip a number or spin on a failing mkdir.
                "mkdir \"$d/run$$\" || exit 1",
                "cat > \"$d/run$$/prompt\"",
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

    /// The warning of the false orders has run.
    fn runs(dir: &Path) -> Vec<String> {
        let mut dirs: Vec<PathBuf> = std::fs::read_dir(dir)
            .into_iter()
            .flatten()
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| {
                path.is_dir()
                    && path
                        .file_name()
                        .is_some_and(|name| name.to_string_lossy().starts_with("run"))
            })
            .collect();
        dirs.sort();
        dirs.into_iter()
            .map(|p| {
                String::from_utf8_lossy(&std::fs::read(p.join("prompt")).unwrap_or_default()).into()
            })
            .collect()
    }

    /// Whether `prompt` belongs to a turn in the room `code`. A code is random, so it can also spell
    /// part of an ordinary word of the prompt.
    fn is_turn_in(prompt: &str, code: &str) -> bool {
        prompt.contains(&format!("in Strix room {code}."))
    }

    #[test]
    fn a_room_code_that_spells_part_of_a_word_matches_only_its_own_turn() {
        let prompt = "You are Coder in Strix room abcd. State the reason.";
        assert!(is_turn_in(prompt, "abcd"));
        assert!(!is_turn_in(prompt, "reas"));
    }

    /// Each room runs correctly once.
    fn assert_ran_once_each(dir: &Path, codes: &[String]) {
        let prompts = runs(dir);
        assert_eq!(prompts.len(), codes.len());
        for code in codes {
            let n = prompts.iter().filter(|p| is_turn_in(p, code)).count();
            assert_eq!(n, 1, "Room {code}");
        }
    }

    fn lines(hub: &Hub, code: &str, part: &str) -> usize {
        hub.messages(code, 0)
            .unwrap()
            .iter()
            .filter(|m| m.body.contains(part))
            .count()
    }

    /// Hold out your hand: the machine is busy opening the process may slow down.
    async fn wait_for(what: &str, mut f: impl FnMut() -> bool, detail: impl FnOnce() -> String) {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(90);
        while !f() {
            assert!(
                tokio::time::Instant::now() < deadline,
                "Timed out waiting for {what} ({})",
                detail()
            );
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    fn debug_state(hub: &Hub, dir: &Path, codes: &[String]) -> String {
        let rooms: Vec<String> = codes
            .iter()
            .map(|c| {
                let members: Vec<String> = hub
                    .members(c)
                    .unwrap_or_default()
                    .into_iter()
                    .map(|m| format!("{}:{}:{:?}", m.id, m.status.as_str(), m.wake_error))
                    .collect();
                let messages: Vec<String> = hub
                    .messages(c, 0)
                    .unwrap_or_default()
                    .into_iter()
                    .map(|m| format!("{}:{}:{}", m.id, m.kind.as_str(), m.body))
                    .collect();
                // Who consumed each wake message, and which CLI runs saw this room.
                let inbox: Vec<String> = hub
                    .conn()
                    .prepare(
                        "SELECT i.message_id, i.wake, i.delivered_at, m.wake_after
                         FROM inbox i JOIN members m ON m.id = i.member_id
                         JOIN rooms r ON r.id = m.room_id WHERE r.code = ?1",
                    )
                    .and_then(|mut stmt| {
                        stmt.query_map([c], |r| {
                            Ok(format!(
                                "msg={} wake={} delivered_at={:?} wake_after={:?}",
                                r.get::<_, i64>(0)?,
                                r.get::<_, i64>(1)?,
                                r.get::<_, Option<i64>>(2)?,
                                r.get::<_, Option<i64>>(3)?,
                            ))
                        })?
                        .collect()
                    })
                    .unwrap_or_default();
                let ran_in: Vec<usize> = runs(dir)
                    .iter()
                    .enumerate()
                    .filter(|(_, prompt)| is_turn_in(prompt, c))
                    .map(|(n, _)| n + 1)
                    .collect();
                format!(
                    "{c}[members={members:?}, ran_in={ran_in:?}, inbox={inbox:?}, messages={messages:?}]"
                )
            })
            .collect();
        let active_runs: Vec<i64> = hub.agent_runs.lock().unwrap().keys().copied().collect();
        let work = hub.agents_with_work().unwrap_or_default();
        let mut entries: Vec<String> = std::fs::read_dir(dir)
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| {
                let path = e.path();
                let prompt = std::fs::read(path.join("prompt")).map(|p| p.len());
                format!("{}:{prompt:?}", e.file_name().to_string_lossy())
            })
            .collect();
        entries.sort();
        format!(
            "dir={entries:?}, runs={}, active_runs={active_runs:?}, agents_with_work={work:?}, memory_pause={:?}, rooms={rooms:?}",
            runs(dir).len(),
            hub.memory_pause()
        )
    }

    // Runtime one stream (defined by `tokio::test` ): the agent round completes the round and the first
    // round starts running, so there must be a turn waiting when the RAM is down.
    #[tokio::test]
    async fn queued_agent_turns_are_put_back_when_memory_drops() {
        let dir = tempfile::tempdir().unwrap();
        let hub = Arc::new(Hub::new(db::open_in_memory().unwrap()));
        let free = Arc::new(AtomicU64::new(50));
        hub.guard_memory(guard(Some(15), &free));
        let total = MAX_WRITE_TURNS + 2;
        let codes: Vec<String> = (0..total)
            .map(|n| {
                // One folder per room: rooms on one folder take turns writing.
                let folder = dir.path().join(format!("project{n}"));
                std::fs::create_dir(&folder).unwrap();
                let room = hub
                    .create_room("", "Work", Some(folder.to_str().unwrap()), "auto")
                    .unwrap();
                hub.conn()
                    .execute("UPDATE rooms SET permission_mode=NULL", [])
                    .unwrap();
                hub.launch_test_agent(&room.code, Provider::Claude, &["Code"])
                    .unwrap();
                hub.post_user_to_write(&room.code, "@Coder start").unwrap();
                room.code
            })
            .collect();
        // Without the session id, the Strix won't find the transcript in `~/.claude`.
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
                codex: None,
                claude_mcp,
                timeout: Duration::from_secs(300),
            },
            ct.clone(),
        ));
        wait_for(
            "all slots to fill",
            || runs(dir.path()).len() == MAX_WRITE_TURNS,
            || debug_state(&hub, dir.path(), &codes),
        )
        .await;
        assert_eq!(
            hub.agent_runs.lock().unwrap().len(),
            MAX_WRITE_TURNS,
            "the other turns wait in the inbox"
        );

        free.store(5, Ordering::SeqCst);
        std::fs::write(dir.path().join("go"), "").unwrap();
        let held = || {
            codes
                .iter()
                .filter(|c| lines(&hub, c, "Available memory is low") == 1)
                .count()
        };
        let idle = || {
            codes.iter().all(|c| {
                hub.members(c)
                    .unwrap()
                    .iter()
                    .all(|m| m.status == crate::hub::MemberStatus::Waiting)
            })
        };
        // Indicates when a missed turn has left the agent's running list.
        wait_for(
            "waiting turns to return to the queue",
            || held() == total - MAX_WRITE_TURNS && idle(),
            || debug_state(&hub, dir.path(), &codes),
        )
        .await;
        assert!(hub.agent_runs.lock().unwrap().is_empty());
        assert_eq!(runs(dir.path()).len(), MAX_WRITE_TURNS);
        assert_eq!(
            hub.agents_with_work().unwrap().len(),
            total - MAX_WRITE_TURNS
        );

        free.store(50, Ordering::SeqCst);
        wait_for(
            "paused turns to run",
            || {
                runs(dir.path()).len() == total
                    && idle()
                    && hub.agent_runs.lock().unwrap().is_empty()
            },
            || debug_state(&hub, dir.path(), &codes),
        )
        .await;
        // A few more beats: no one runs again.
        tokio::time::sleep(TICK * 2 + Duration::from_millis(500)).await;
        assert_ran_once_each(dir.path(), &codes);
        assert!(hub.agents_with_work().unwrap().is_empty());
        for code in &codes {
            assert_eq!(lines(&hub, code, "could not run"), 0);
            assert!(
                hub.members(code)
                    .unwrap()
                    .iter()
                    .all(|m| m.wake_error.is_none())
            );
        }
        ct.cancel();
    }

    #[tokio::test]
    async fn deleting_a_room_stops_its_running_turn() {
        let dir = tempfile::tempdir().unwrap();
        let hub = Arc::new(Hub::new(db::open_in_memory().unwrap()));
        let room = hub
            .create_room("", "Work", Some(dir.path().to_str().unwrap()), "auto")
            .unwrap();
        hub.conn()
            .execute("UPDATE rooms SET permission_mode=NULL", [])
            .unwrap();
        let member = hub
            .launch_test_agent(&room.code, Provider::Claude, &["Code"])
            .unwrap();
        hub.post_user_to_write(&room.code, "@Coder start").unwrap();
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
                codex: None,
                claude_mcp,
                timeout: Duration::from_secs(300),
            },
            ct.clone(),
        ));
        wait_for(
            "the turn to start",
            || runs(dir.path()).len() == 1,
            || debug_state(&hub, dir.path(), std::slice::from_ref(&room.code)),
        )
        .await;
        let exited = hub.turn_exits.lock().unwrap()[&member].clone();
        assert!(!exited.is_cancelled(), "the turn is running");

        hub.delete_room(&room.code).await.unwrap();

        // The CLI never got its `go` file: only cancellation can have ended the turn.
        assert!(exited.is_cancelled());
        assert!(hub.agent_runs.lock().unwrap().is_empty());
        assert!(hub.activity.lock().unwrap().is_empty());
        tokio::time::sleep(TICK + Duration::from_millis(500)).await;
        assert_eq!(runs(dir.path()).len(), 1);
        let rows: i64 = hub
            .conn()
            .query_row(
                "SELECT (SELECT count(*) FROM rooms) + (SELECT count(*) FROM members)
                      + (SELECT count(*) FROM messages)",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(rows, 0);
        ct.cancel();
    }

    #[cfg(windows)]
    #[test]
    fn reads_physical_memory_on_windows() {
        let m = read_memory().expect("expected memory statistics");
        assert!(m.total > 0 && m.available <= m.total, "{m:?}");
    }
}
