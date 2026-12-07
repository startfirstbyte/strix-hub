//! Lõi của Hub: phòng, thành viên, tin nhắn, định tuyến và gói bối cảnh.
//!
//! Mọi ghi vào database đi qua đây. Công cụ MCP và API quản lý chỉ gọi các
//! hàm công khai của [`Hub`].

use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use anyhow::{Result, anyhow, bail};
use rand::Rng;
use rusqlite::{Connection, OptionalExtension, params};
use serde::Serialize;
use tokio::sync::{Notify, mpsc::UnboundedSender};

use crate::{db::SECRETARY_TEMPLATE, text};

/// Tin dài hơn mức này (ước lượng token) bị trả lại.
pub const MAX_MESSAGE_TOKENS: usize = 1500;
/// Trần token cho phần tin trong gói bối cảnh.
pub const CONTEXT_BUDGET_TOKENS: usize = 8000;
/// `hub_wait` chờ tối đa chừng này giây.
pub const MAX_WAIT_SECS: u64 = 45;
/// Phiên nghe trong cửa sổ quá chừng này giây không gọi Hub thì coi là mất kết nối.
pub const OFFLINE_AFTER_SECS: i64 = 120;
/// Phiên cửa sổ nghe quá chừng này giây mà không có việc thì được bảo ngừng nghe và ngủ.
pub const IDLE_WINDOW_SECS: i64 = 15 * 60;
/// Phiên cửa sổ đã hỏi hoặc giao việc thì được chờ câu trả lời tới chừng này giây rồi mới ngủ.
pub const REPLY_WAIT_SECS: i64 = 60 * 60;
/// Yêu cầu quyền (mọi trạng thái) cũ hơn chừng này thì xoá. Quy tắc tạo từ yêu cầu vẫn giữ.
pub const PERMISSION_REQUEST_RETENTION_SECS: i64 = 90 * 86_400;
/// Dòng inbox đã giao cũ hơn chừng này thì xoá: chỉ là sổ giao tin, tin vẫn còn trong `messages`.
pub const DELIVERED_INBOX_RETENTION_SECS: i64 = 14 * 86_400;
/// Yêu cầu của người dùng còn hiệu lực để thư ký giao việc trong chừng này giây.
pub const REQUEST_TTL_SECS: i64 = 6 * 3600;

/// Báo cho bộ chạy thư ký biết phòng nào cần một lượt thư ký.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SecretaryCall {
    /// Chạy ngay: người dùng hỏi, hoặc có người mất kết nối.
    Now(i64),
    /// Có tin mới: gom một lúc rồi chạy.
    Later(i64),
}

pub struct Hub {
    db: Mutex<Connection>,
    wakers: Mutex<HashMap<i64, Arc<Notify>>>,
    pub base_url: String,
    secretary_tx: Mutex<Option<UnboundedSender<SecretaryCall>>>,
    auto_secretary: AtomicBool,
    /// Dấu vân tay và số phiên bản canvas của từng phòng (chỉ giữ trong bộ nhớ).
    pub(crate) canvas: Mutex<HashMap<i64, (u64, i64)>>,
    /// Phòng cần kiểm tra git và PR ngay ở vòng tới.
    pub(crate) git_kicked: Mutex<std::collections::HashSet<i64>>,
    pub(crate) git_kick: Notify,
    /// Lượt agent đang chạy, để dừng khi agent bị xoá khỏi phòng.
    pub(crate) agent_runs: Mutex<HashMap<i64, tokio_util::sync::CancellationToken>>,
    /// Agent vừa được người dùng mở lại: vòng agent bỏ thời gian chờ thử lại của nó.
    pub(crate) wake_now: Mutex<std::collections::HashSet<i64>>,
    /// Lần người dùng mở lại (Resume, Restart) gần nhất của từng agent: lượt bắt đầu trước
    /// mốc này mà hỏng thì không ghi lỗi, không lùi lượt sau.
    pub(crate) resumed_at: Mutex<HashMap<i64, std::time::Instant>>,
    /// Lần Claude Code đang chờ người dùng quyết định một thẻ quyền giữa lượt: id thẻ →
    /// (thành viên, nơi gửi quyết định).
    pub(crate) prompt_waiters: Mutex<HashMap<i64, (i64, crate::permissions::PromptWaiter)>>,
    /// Thẻ quyền đã được duyệt thẳng cho lượt đang chờ: sau lượt không cần tin gọi lại.
    pub(crate) answered_in_turn: Mutex<std::collections::HashSet<i64>>,
    /// Canh RAM trống: thiếu thì không mở lượt mới (xem `memguard.rs`).
    pub(crate) memory: Mutex<crate::memguard::MemoryGuard>,
}

#[derive(Debug, Clone)]
pub struct Member {
    pub id: i64,
    pub room_id: i64,
    pub label: String,
    pub app: String,
    pub role_id: Option<i64>,
    pub role_name: Option<String>,
    pub observer: bool,
    pub read_upto: Option<i64>,
    pub key: String,
    pub status: String,
    summary_seen: i64,
    memory_seen: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct RoomInfo {
    pub id: i64,
    pub code: String,
    pub name: String,
    pub goal: String,
    pub mode: String,
    pub project: Option<String>,
    /// Số của dự án (để lấy quy tắc cấp quyền theo dự án); None nếu phòng chưa có thư mục.
    pub project_id: Option<i64>,
    pub folder: Option<String>,
    pub invite_url: String,
    pub invite_text: String,
    /// Số yêu cầu cấp quyền của agent đang chờ người dùng duyệt.
    pub pending_permissions: i64,
    /// Người dùng đã ghim phòng lên đầu menu trái.
    pub pinned: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct MessageView {
    pub id: i64,
    pub kind: String,
    pub from: String,
    pub role: Option<String>,
    pub body: String,
    pub reply_to: Option<i64>,
    pub created_at: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct MemberView {
    pub id: i64,
    pub label: String,
    pub app: String,
    pub role: Option<String>,
    pub status: String,
    pub observer: bool,
    /// Strix tự mở và chạy agent này.
    pub launched: bool,
    pub model: Option<String>,
    pub effort: Option<String>,
    /// Agent Strix mở: lượt gần nhất hỏng vì lỗi này (đang ngủ chờ thử lại); `None` = bình thường.
    pub wake_error: Option<String>,
    /// Người duy nhất được ghi file của phòng.
    pub writer: bool,
    /// Phiên cửa sổ đã ngừng nghe vì lâu không có việc: đang ngủ, tin được giữ.
    pub asleep: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct HandoffView {
    pub id: i64,
    pub from: Option<String>,
    pub to_role: String,
    pub brief: String,
    pub status: String,
}

pub struct JoinArgs<'a> {
    pub room: &'a str,
    pub app: &'a str,
    pub label: Option<&'a str>,
    pub model: Option<&'a str>,
    pub folder: Option<&'a str>,
    pub member_key: Option<&'a str>,
}

impl Hub {
    pub fn new(conn: Connection, base_url: impl Into<String>) -> Self {
        Self {
            db: Mutex::new(conn),
            wakers: Mutex::new(HashMap::new()),
            base_url: base_url.into(),
            secretary_tx: Mutex::new(None),
            auto_secretary: AtomicBool::new(false),
            canvas: Mutex::new(HashMap::new()),
            git_kicked: Mutex::new(Default::default()),
            git_kick: Notify::new(),
            agent_runs: Mutex::new(HashMap::new()),
            wake_now: Mutex::new(Default::default()),
            resumed_at: Mutex::new(HashMap::new()),
            prompt_waiters: Mutex::new(HashMap::new()),
            answered_in_turn: Mutex::new(Default::default()),
            memory: Mutex::new(crate::memguard::MemoryGuard::off()),
        }
    }

    /// Bật thư ký tự động: phòng mới có sẵn thư ký, và các sự kiện được gửi vào `tx`.
    pub fn enable_secretary(&self, tx: UnboundedSender<SecretaryCall>) {
        *self.secretary_tx.lock().expect("secretary tx") = Some(tx);
        self.auto_secretary.store(true, Ordering::SeqCst);
    }

    pub(crate) fn call_secretary(&self, call: SecretaryCall) {
        if let Some(tx) = self.secretary_tx.lock().expect("secretary tx").as_ref() {
            let _ = tx.send(call);
        }
    }

    pub(crate) fn conn(&self) -> std::sync::MutexGuard<'_, Connection> {
        self.db.lock().expect("db mutex")
    }

    fn waker(&self, member_id: i64) -> Arc<Notify> {
        self.wakers
            .lock()
            .expect("wakers")
            .entry(member_id)
            .or_default()
            .clone()
    }

    pub(crate) fn wake(&self, ids: &[i64]) {
        for id in ids {
            self.waker(*id).notify_one();
        }
    }

    // ---------------------------------------------------------------- phòng

    pub fn create_room(
        &self,
        name: &str,
        goal: &str,
        folder: Option<&str>,
        mode: &str,
    ) -> Result<RoomInfo> {
        if !matches!(mode, "review" | "auto") {
            bail!("mode phải là review hoặc auto");
        }
        let name = match name.trim() {
            "" => text::title_from_goal(goal),
            n => n.to_string(),
        };
        if name.is_empty() {
            bail!("cần mô tả việc cần làm hoặc tên phòng");
        }
        let conn = self.conn();
        let project_id = match folder {
            Some(f) if !f.trim().is_empty() => Some(upsert_project(&conn, f.trim())?),
            _ => None,
        };
        let code = loop {
            let c = random_code(4);
            let taken: bool = conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM rooms WHERE code=?1)",
                [&c],
                |r| r.get(0),
            )?;
            if !taken {
                break c;
            }
        };
        conn.execute(
            "INSERT INTO rooms(code, project_id, name, goal, mode, last_opened_at) VALUES (?1, ?2, ?3, ?4, ?5, unixepoch())",
            params![code, project_id, name, goal, mode],
        )?;
        if self.auto_secretary.load(Ordering::SeqCst) {
            add_secretary(&conn, conn.last_insert_rowid())?;
        }
        drop(conn);
        self.room_info(&code)
    }

    pub fn room_info(&self, code: &str) -> Result<RoomInfo> {
        let conn = self.conn();
        let (id, name, goal, mode, project, folder, project_id, pinned) = conn
            .query_row(
                "SELECT r.id, r.name, r.goal, r.mode, p.name, p.folder, r.project_id, r.pinned FROM rooms r LEFT JOIN projects p ON p.id = r.project_id WHERE r.code = ?1",
                [code],
                |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?, r.get::<_, String>(3)?, r.get::<_, Option<String>>(4)?, r.get::<_, Option<String>>(5)?, r.get::<_, Option<i64>>(6)?, r.get::<_, bool>(7)?)),
            )
            .optional()?
            .ok_or_else(|| anyhow!("không có phòng {code}"))?;
        let invite_url = format!("{}/r/{code}", self.base_url);
        let invite_text = format!(
            "Vào phòng họp Strix \"{name}\": gọi công cụ hub_join với room_url = {invite_url}, rồi làm theo hướng dẫn nó trả về."
        );
        let pending_permissions = crate::permissions::pending_count(&conn, id)?;
        Ok(RoomInfo {
            id,
            code: code.to_string(),
            name,
            goal,
            mode,
            project,
            project_id,
            folder,
            invite_url,
            invite_text,
            pending_permissions,
            pinned,
        })
    }

    /// Các phòng đang mở: phòng ghim trước, rồi theo hoạt động mới nhất
    /// (tin cuối trong phòng, hoặc lần người dùng tạo/nhắn).
    pub fn list_rooms(&self) -> Result<Vec<RoomInfo>> {
        let codes: Vec<String> = {
            let conn = self.conn();
            let mut stmt = conn.prepare(
                "SELECT code FROM rooms r WHERE status='open' ORDER BY pinned DESC,
                   MAX(COALESCE(last_opened_at, created_at),
                       COALESCE((SELECT created_at FROM messages WHERE room_id = r.id ORDER BY id DESC LIMIT 1), 0)) DESC,
                   id DESC",
            )?;
            stmt.query_map([], |r| r.get(0))?
                .collect::<Result<_, _>>()?
        };
        codes.iter().map(|c| self.room_info(c)).collect()
    }

    /// Ghim hoặc bỏ ghim phòng. Chỉ người dùng làm (API), agent không có công cụ này.
    pub fn set_pinned(&self, code: &str, pinned: bool) -> Result<()> {
        let n = self.conn().execute(
            "UPDATE rooms SET pinned = ?2 WHERE code = ?1 AND status = 'open'",
            params![code, pinned],
        )?;
        if n == 0 {
            bail!("không có phòng đang mở {code}");
        }
        Ok(())
    }

    pub fn members(&self, code: &str) -> Result<Vec<MemberView>> {
        let conn = self.conn();
        let mut stmt = conn.prepare(
            "SELECT m.id, m.label, m.app, ro.name, m.status, m.observer, m.launched_by_hub, m.model, m.effort, m.wake_error, r.writer_member_id IS m.id, m.slept_at IS NOT NULL FROM members m JOIN rooms r ON r.id = m.room_id
             LEFT JOIN roles ro ON ro.id = m.role_id WHERE r.code = ?1 AND m.status != 'removed' ORDER BY m.id",
        )?;
        let rows = stmt
            .query_map([code], |r| {
                Ok(MemberView {
                    id: r.get(0)?,
                    label: r.get(1)?,
                    app: r.get(2)?,
                    role: r.get(3)?,
                    status: r.get(4)?,
                    observer: r.get::<_, i64>(5)? != 0,
                    launched: r.get::<_, i64>(6)? != 0,
                    model: r.get(7)?,
                    effort: r.get(8)?,
                    wake_error: r.get(9)?,
                    writer: r.get(10)?,
                    asleep: r.get(11)?,
                })
            })?
            .collect::<Result<_, _>>()?;
        Ok(rows)
    }

    pub fn messages(&self, code: &str, after: i64) -> Result<Vec<MessageView>> {
        let conn = self.conn();
        let room_id = room_id(&conn, code)?;
        load_messages(&conn, room_id, after, None)
    }

    pub fn handoffs(&self, code: &str) -> Result<Vec<HandoffView>> {
        let conn = self.conn();
        let mut stmt = conn.prepare(
            "SELECT h.id, m.label, ro.name, h.brief, h.status FROM handoffs h JOIN rooms r ON r.id = h.room_id
             JOIN roles ro ON ro.id = h.to_role_id LEFT JOIN members m ON m.id = h.from_member_id
             WHERE r.code = ?1 ORDER BY h.id",
        )?;
        let rows = stmt
            .query_map([code], |r| {
                Ok(HandoffView {
                    id: r.get(0)?,
                    from: r.get(1)?,
                    to_role: r.get(2)?,
                    brief: r.get(3)?,
                    status: r.get(4)?,
                })
            })?
            .collect::<Result<_, _>>()?;
        Ok(rows)
    }

    // ------------------------------------------------------------ thành viên

    /// Vào phòng hoặc vào lại bằng `member_key`. Trả về gói bối cảnh đầu tiên.
    pub fn join(&self, a: JoinArgs<'_>) -> Result<String> {
        let code = parse_room_ref(a.room)?;
        let replace = replace_token(a.room);
        let conn = self.conn();
        let rid = room_id(&conn, &code)?;
        if let Some(key) = a.member_key
            && let Some(m) = find_member(&conn, key)?
        {
            {
                if m.room_id != rid {
                    bail!("member_key này thuộc phòng khác");
                }
                conn.execute(
                    "UPDATE members SET status = CASE WHEN role_id IS NULL AND observer = 0 THEN 'waiting_role' ELSE 'waiting' END,
                     last_seen_at = unixepoch(), summary_seen_version = -1, idle_since = NULL, slept_at = NULL WHERE id = ?1",
                    [m.id],
                )?;
                let m = find_member(&conn, key)?.expect("vừa đọc");
                return briefing(&conn, &m, true);
            }
        }
        let app = a.app.trim();
        if !matches!(app, "claude_code" | "antigravity") {
            bail!("app phải là claude_code hoặc antigravity");
        }
        let label = match a.label.map(str::trim).filter(|s| !s.is_empty()) {
            Some(l) => l.to_string(),
            None => {
                let n: i64 = conn.query_row(
                    "SELECT count(*) FROM members WHERE room_id=?1 AND app=?2",
                    params![rid, app],
                    |r| r.get(0),
                )?;
                format!("{} {}", app_display(app), n + 1)
            }
        };
        let key = format!("mk_{}", random_code(10));
        conn.execute(
            "INSERT INTO members(room_id, app, label, model, folder, session_key, wake_mode, status, last_seen_at, summary_seen_version)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'listen', 'waiting_role', unixepoch(), -1)",
            params![rid, app, label, a.model, a.folder, key],
        )?;
        let mid = conn.last_insert_rowid();
        let replaced = match replace {
            Some(t) => take_replacement(&conn, rid, &t, mid)?,
            None => false,
        };
        if !replaced {
            insert_event(&conn, rid, &format!("{label} vừa vào phòng, chưa có vai."))?;
        }
        let m = member_by_id(&conn, mid)?;
        briefing(&conn, &m, true)
    }

    pub fn member(&self, key: &str) -> Result<Member> {
        self.touch(key, false)
    }

    /// Ghi nhận một lần agent gọi Hub: phiên đang ngủ hoặc mất kết nối trở lại bình thường.
    /// `listening` là lần gọi `hub_wait`: đồng hồ nghe không có việc chạy tiếp; nó tính lại
    /// từ đầu sau mọi công cụ khác, sau khi ngủ, hoặc khi vòng chờ bị đứt quãng (phiên làm
    /// việc khác hơn [`OFFLINE_AFTER_SECS`] rồi mới nghe lại).
    fn touch(&self, key: &str, listening: bool) -> Result<Member> {
        let conn = self.conn();
        let m = find_member(&conn, key)?.ok_or_else(|| {
            anyhow!("member_key không đúng. Gọi hub_join với link lời mời trước.")
        })?;
        conn.execute(
            "UPDATE members SET idle_since = CASE
                 WHEN NOT ?2 THEN NULL
                 WHEN idle_since IS NULL OR slept_at IS NOT NULL OR last_seen_at < unixepoch() - ?3 THEN unixepoch()
                 ELSE idle_since END,
             slept_at = NULL, last_seen_at = unixepoch() WHERE id = ?1",
            params![m.id, listening, OFFLINE_AFTER_SECS],
        )?;
        if m.status == "offline" {
            conn.execute(
                "UPDATE members SET status = CASE WHEN role_id IS NULL AND observer = 0 THEN 'waiting_role' ELSE 'waiting' END WHERE id = ?1",
                [m.id],
            )?;
            insert_event(&conn, m.room_id, &format!("{} đã kết nối lại.", m.label))?;
        }
        Ok(m)
    }

    /// Người dùng gán vai (hoặc Chỉ quan sát khi `role` = None).
    pub fn assign_role(&self, member_id: i64, role: Option<&str>) -> Result<()> {
        let conn = self.conn();
        let m = member_by_id(&conn, member_id)?;
        match role {
            None => {
                conn.execute("UPDATE members SET role_id=NULL, observer=1, status='waiting', summary_seen_version=-1 WHERE id=?1", [member_id])?;
                // Người chỉ quan sát không ghi file: bỏ chọn người ghi nếu là họ.
                clear_writer(&conn, m.room_id, member_id)?;
                insert_event(&conn, m.room_id, &format!("{} chỉ quan sát.", m.label))?;
            }
            Some(name) => {
                let (role_id, template): (i64, Option<String>) = conn
                    .query_row(
                        "SELECT id, template_id FROM roles WHERE lower(name)=lower(?1)",
                        [name],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .optional()?
                    .ok_or_else(|| anyhow!("không có vai {name}"))?;
                let secretary = template.as_deref() == Some(SECRETARY_TEMPLATE);
                conn.execute(
                    "UPDATE members SET role_id=?2, observer=?3, status='waiting', summary_seen_version=-1 WHERE id=?1",
                    params![member_id, role_id, secretary as i64],
                )?;
                if secretary {
                    conn.execute(
                        "UPDATE rooms SET secretary_member_id=?2 WHERE id=?1",
                        params![m.room_id, member_id],
                    )?;
                    clear_writer(&conn, m.room_id, member_id)?;
                }
                let msg = insert_event(&conn, m.room_id, &format!("{} nhận vai {name}.", m.label))?;
                conn.execute(
                    "INSERT OR IGNORE INTO inbox(member_id, message_id, wake) VALUES (?1, ?2, 1)",
                    params![member_id, msg],
                )?;
            }
        }
        drop(conn);
        self.wake(&[member_id]);
        Ok(())
    }

    /// Chọn người duy nhất được ghi file của phòng; `None` = ai cũng được ghi. Agent Strix
    /// mở khác bị chặn sửa file ngoài `.strix/` từ lượt sau; agent nối từ cửa sổ chỉ được báo.
    pub fn set_writer(&self, code: &str, member_id: Option<i64>) -> Result<()> {
        let conn = self.conn();
        let rid = room_id(&conn, code)?;
        let text = match member_id {
            Some(id) => {
                let m = member_by_id(&conn, id)?;
                if m.room_id != rid || m.status == "removed" {
                    bail!("thành viên không ở phòng này");
                }
                if m.observer || m.app == "secretary" {
                    bail!("thư ký và thành viên chỉ quan sát không làm người ghi file được");
                }
                format!(
                    "{} là người duy nhất được ghi file; thành viên khác chỉ đọc và đề xuất. Agent đang chạy dở áp dụng từ lượt sau.",
                    m.label
                )
            }
            None => "Mọi thành viên đều được ghi file (agent đang chạy dở áp dụng từ lượt sau).".to_string(),
        };
        conn.execute(
            "UPDATE rooms SET writer_member_id=?2 WHERE id=?1",
            params![rid, member_id],
        )?;
        insert_event(&conn, rid, &text)?;
        // Mọi người cần biết luật mới ở lượt sau: gửi lại phần đầu gói bối cảnh.
        conn.execute(
            "UPDATE members SET summary_seen_version = -1 WHERE room_id = ?1 AND status != 'removed'",
            [rid],
        )?;
        Ok(())
    }

    // -------------------------------------------------------------- tin nhắn

    pub fn post_user(&self, code: &str, body: &str) -> Result<i64> {
        let (id, woken, rid) = {
            let conn = self.conn();
            let rid = room_id(&conn, code)?;
            let (id, w) = post_inner(&conn, rid, None, "chat", body, None)?;
            (id, w, rid)
        };
        self.wake(&woken);
        self.call_secretary(SecretaryCall::Later(rid));
        Ok(id)
    }

    pub fn post_agent(&self, key: &str, body: &str, reply_to: Option<i64>) -> Result<String> {
        let m = self.member(key)?;
        if m.observer {
            bail!("thành viên chỉ quan sát không gửi tin vào phòng");
        }
        if m.role_id.is_none() {
            bail!("bạn chưa có vai. Gọi hub_wait để chờ người dùng gán vai.");
        }
        let tokens = text::estimate_tokens(body);
        if tokens > MAX_MESSAGE_TOKENS {
            bail!(
                "tin dài khoảng {tokens} token, quá {MAX_MESSAGE_TOKENS}. Ghi nội dung dài vào file trong thư mục dự án và chỉ gửi đường dẫn."
            );
        }
        let (id, woken) = {
            let conn = self.conn();
            check_turn_limit(&conn, &m)?;
            post_inner(&conn, m.room_id, Some(&m), "chat", body, reply_to)?
        };
        self.wake(&woken);
        self.call_secretary(SecretaryCall::Later(m.room_id));
        if let Err(e) = self.link_prs_from_text(m.room_id, body, "agent") {
            tracing::warn!("gắn PR từ tin #{id}: {e}");
        }
        Ok(if woken.is_empty() {
            format!(
                "đã gửi #{id}. Không ai được đánh thức; ai cần sẽ đọc ở lượt sau. Gọi @vai để đánh thức người cần làm."
            )
        } else {
            format!("đã gửi #{id}, đánh thức {} người.", woken.len())
        })
    }

    /// Lấy ngay tin chưa đọc, kèm phần bối cảnh đã đổi.
    pub fn read(&self, key: &str) -> Result<String> {
        let m = self.member(key)?;
        let conn = self.conn();
        briefing(&conn, &m, false)
    }

    /// Chờ đến khi có tin đánh thức mình, tối đa `timeout_s` giây.
    pub async fn wait(&self, key: &str, timeout_s: u64) -> Result<String> {
        let m = self.touch(key, true)?;
        let notify = self.waker(m.id);
        let timeout = Duration::from_secs(timeout_s.clamp(1, MAX_WAIT_SECS));
        let deadline = tokio::time::Instant::now() + timeout;
        loop {
            let notified = notify.notified();
            if self.has_wake(m.id)? {
                return self.read(key);
            }
            if tokio::time::timeout_at(deadline, notified).await.is_err() {
                if let Some(stop) = self.sleep_if_idle(&m)? {
                    return Ok(stop);
                }
                return Ok("Chưa có tin cần bạn. Gọi hub_wait lần nữa để tiếp tục nghe.".into());
            }
        }
    }

    /// Phiên cửa sổ (không do Strix mở) nghe quá [`IDLE_WINDOW_SECS`] mà không có việc
    /// (#20): chuyển sang ngủ, ghi một dòng vào phòng và trả lời nhắn bảo agent ngừng nghe.
    /// Không áp dụng khi agent còn chờ người dùng gán vai, duyệt quyền hoặc duyệt giao việc
    /// (do nó đề xuất hay gửi tới vai của nó) (Hub đã hẹn sẽ
    /// đánh thức nó), đang chờ trả lời cho câu hỏi hay việc nó vừa gửi (tối đa
    /// [`REPLY_WAIT_SECS`]), hay đang có tin đánh thức. Thư ký và người chỉ quan sát không ngủ.
    fn sleep_if_idle(&self, m: &Member) -> Result<Option<String>> {
        let conn = self.conn();
        let n = conn.execute(
            "UPDATE members SET status = 'waiting', slept_at = unixepoch(), idle_since = NULL
             WHERE id = ?1 AND launched_by_hub = 0 AND status != 'removed' AND role_id IS NOT NULL AND observer = 0
               AND idle_since < unixepoch() - ?2
               AND NOT EXISTS(SELECT 1 FROM inbox WHERE member_id = ?1 AND wake = 1 AND delivered_at IS NULL)
               AND NOT EXISTS(SELECT 1 FROM permission_requests WHERE member_id = ?1 AND status = 'pending'
                              AND created_at > unixepoch() - ?3)
               AND NOT EXISTS(SELECT 1 FROM messages q WHERE q.member_id = ?1 AND q.created_at > unixepoch() - ?4
                              AND (q.body LIKE 'ASK%' OR q.body LIKE 'BLOCKED%'
                                   OR EXISTS(SELECT 1 FROM inbox i WHERE i.message_id = q.id AND i.wake = 1 AND i.member_id != ?1))
                              AND NOT EXISTS(SELECT 1 FROM inbox r WHERE r.member_id = ?1 AND r.wake = 1 AND r.message_id > q.id))
               AND NOT EXISTS(SELECT 1 FROM handoffs d WHERE d.from_member_id = ?1 AND d.status = 'approved' AND d.decided_at > unixepoch() - ?4
                              AND NOT EXISTS(SELECT 1 FROM inbox r JOIN messages x ON x.id = r.message_id
                                             WHERE r.member_id = ?1 AND r.wake = 1 AND x.created_at > d.decided_at))
               AND NOT EXISTS(SELECT 1 FROM handoffs h WHERE h.room_id = members.room_id AND h.status = 'proposed'
                              AND (h.from_member_id = ?1 OR h.to_role_id = members.role_id))",
            params![
                m.id,
                IDLE_WINDOW_SECS,
                crate::permissions::REQUEST_TTL_SECS,
                REPLY_WAIT_SECS
            ],
        )?;
        if n == 0 {
            return Ok(None);
        }
        let minutes = IDLE_WINDOW_SECS / 60;
        insert_event(
            &conn,
            m.room_id,
            &format!(
                "{} nghe hơn {minutes} phút không có việc nên chuyển sang ngủ; bạn có thể đóng cửa sổ của nó. Tin gửi cho nó được giữ lại.",
                m.label
            ),
        )?;
        Ok(Some(format!(
            "Bạn đã nghe hơn {minutes} phút mà không có việc. Ngừng nghe: không gọi hub_wait hay công cụ hub_ nào nữa, báo người dùng rằng họ có thể đóng cửa sổ này, rồi kết thúc lượt. Tin gửi cho bạn được giữ lại; khi người dùng bảo làm tiếp, gọi hub_read với member_key = {}.",
            m.key
        )))
    }

    pub(crate) fn has_wake(&self, member_id: i64) -> Result<bool> {
        let conn = self.conn();
        Ok(conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM inbox WHERE member_id=?1 AND wake=1 AND delivered_at IS NULL)",
            [member_id],
            |r| r.get(0),
        )?)
    }

    pub fn handoff(&self, key: &str, to_role: &str, brief: &str) -> Result<String> {
        let m = self.member(key)?;
        self.handoff_as(&m, to_role, brief, false)
    }

    /// `on_users_behalf`: việc thư ký giao theo yêu cầu của người dùng. Yêu cầu đó
    /// đã là sự đồng ý của người dùng, nên giao luôn ở cả chế độ Duyệt.
    fn handoff_as(
        &self,
        m: &Member,
        to_role: &str,
        brief: &str,
        on_users_behalf: bool,
    ) -> Result<String> {
        let woken;
        let reply = {
            let conn = self.conn();
            let to_role_id: i64 = conn
                .query_row(
                    "SELECT id FROM roles WHERE lower(name)=lower(?1)",
                    [to_role],
                    |r| r.get(0),
                )
                .optional()?
                .ok_or_else(|| anyhow!("không có vai {to_role}"))?;
            let body = if on_users_behalf {
                format!("giao việc thay bạn cho @{to_role}: {brief}")
            } else {
                format!("đề xuất giao việc cho @{to_role}: {brief}")
            };
            let (msg_id, _) = post_inner_silent(&conn, m.room_id, Some(m), "handoff", &body)?;
            conn.execute(
                "INSERT INTO handoffs(room_id, message_id, from_member_id, to_role_id, brief) VALUES (?1, ?2, ?3, ?4, ?5)",
                params![m.room_id, msg_id, m.id, to_role_id, brief],
            )?;
            let hid = conn.last_insert_rowid();
            let mode: String =
                conn.query_row("SELECT mode FROM rooms WHERE id=?1", [m.room_id], |r| {
                    r.get(0)
                })?;
            if on_users_behalf {
                woken = approve_handoff(&conn, hid)?;
                format!("đã giao việc cho {to_role}.")
            } else if mode == "auto" {
                woken = approve_handoff(&conn, hid)?;
                format!("đã giao việc cho {to_role} (chế độ Tự động).")
            } else {
                woken = vec![];
                format!("đã gửi đề xuất #{hid}; chờ người dùng duyệt.")
            }
        };
        self.wake(&woken);
        Ok(reply)
    }

    pub fn decide_handoff(&self, id: i64, approve: bool) -> Result<()> {
        let woken = {
            let conn = self.conn();
            let status: String = conn
                .query_row("SELECT status FROM handoffs WHERE id=?1", [id], |r| {
                    r.get(0)
                })
                .optional()?
                .ok_or_else(|| anyhow!("không có đề xuất #{id}"))?;
            if status != "proposed" {
                bail!("đề xuất #{id} đã được quyết định");
            }
            if approve {
                approve_handoff(&conn, id)?
            } else {
                conn.execute(
                    "UPDATE handoffs SET status='declined', decided_at=unixepoch() WHERE id=?1",
                    [id],
                )?;
                vec![]
            }
        };
        self.wake(&woken);
        Ok(())
    }

    pub fn note(&self, key: &str, kind: &str, body: &str) -> Result<String> {
        if !matches!(kind, "decision" | "constraint" | "question") {
            bail!("kind phải là decision, constraint hoặc question");
        }
        let m = self.member(key)?;
        let conn = self.conn();
        conn.execute(
            "INSERT INTO room_notes(room_id, kind, text, member_id) VALUES (?1, ?2, ?3, ?4)",
            params![m.room_id, kind, body, m.id],
        )?;
        Ok(format!("đã ghi #{}.", conn.last_insert_rowid()))
    }

    pub fn status(&self, key: &str, state: &str) -> Result<String> {
        let db_state = match state {
            "working" => "working",
            "waiting" | "done" => "waiting",
            _ => bail!("state phải là working, waiting hoặc done"),
        };
        let m = self.member(key)?;
        self.conn().execute(
            "UPDATE members SET status=?2 WHERE id=?1",
            params![m.id, db_state],
        )?;
        Ok("ok".into())
    }

    pub fn search(&self, key: &str, query: &str, limit: usize) -> Result<String> {
        let m = self.member(key)?;
        let q = text::fts_query(query);
        if q.is_empty() {
            bail!("query trống");
        }
        let limit = limit.clamp(1, 20) as i64;
        let conn = self.conn();
        let mut out = String::new();
        let mut stmt = conn.prepare(
            "SELECT m.id, COALESCE(m.role_name, CASE WHEN m.member_id IS NULL THEN 'Bạn' ELSE 'agent' END), snippet(messages_fts, 0, '[', ']', '…', 16)
             FROM messages_fts JOIN messages m ON m.id = messages_fts.rowid
             WHERE messages_fts MATCH ?1 AND m.room_id = ?2 ORDER BY rank LIMIT ?3",
        )?;
        let rows = stmt.query_map(params![q, m.room_id, limit], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        })?;
        for row in rows {
            let (id, who, snip) = row?;
            out.push_str(&format!("#{id} {who}: {snip}\n"));
        }
        let mut stmt = conn.prepare(
            "SELECT pm.id, pm.kind, pm.text FROM project_memory_fts JOIN project_memory pm ON pm.id = project_memory_fts.rowid
             JOIN rooms r ON r.project_id = pm.project_id
             WHERE project_memory_fts MATCH ?1 AND r.id = ?2 AND pm.status = 'active' ORDER BY rank LIMIT ?3",
        )?;
        let rows = stmt.query_map(params![q, m.room_id, limit], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        })?;
        for row in rows {
            let (id, kind, t) = row?;
            out.push_str(&format!("trí nhớ m{id} [{}]: {t}\n", text::kind_vi(&kind)));
        }
        Ok(if out.is_empty() {
            "không tìm thấy.".into()
        } else {
            out
        })
    }

    pub fn remember(&self, key: &str, kind: &str, body: &str) -> Result<String> {
        if !matches!(kind, "decision" | "constraint" | "fact") {
            bail!("kind phải là decision, constraint hoặc fact");
        }
        let m = self.member(key)?;
        let conn = self.conn();
        let project: Option<i64> = conn.query_row(
            "SELECT project_id FROM rooms WHERE id=?1",
            [m.room_id],
            |r| r.get(0),
        )?;
        let project = project.ok_or_else(|| {
            anyhow!("phòng này chưa gắn với thư mục dự án nên chưa có trí nhớ dự án")
        })?;
        conn.execute(
            "INSERT INTO project_memory(project_id, kind, text, source_room_id, proposed_by) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![project, kind, body, m.room_id, m.id],
        )?;
        Ok(format!(
            "đã đề xuất m{}; chờ người dùng duyệt.",
            conn.last_insert_rowid()
        ))
    }

    pub fn forget(&self, key: &str, memory_id: i64, reason: &str) -> Result<String> {
        let m = self.member(key)?;
        let conn = self.conn();
        let n = conn.execute(
            "UPDATE project_memory SET status='remove_proposed', updated_at=unixepoch()
             WHERE id=?1 AND status='active' AND project_id=(SELECT project_id FROM rooms WHERE id=?2)",
            params![memory_id, m.room_id],
        )?;
        if n == 0 {
            bail!("không có mục trí nhớ m{memory_id} đang dùng trong dự án này");
        }
        insert_event(
            &conn,
            m.room_id,
            &format!("{} đề xuất bỏ trí nhớ m{memory_id}: {reason}", m.label),
        )?;
        Ok("đã đề xuất bỏ; chờ người dùng duyệt.".into())
    }

    /// Người dùng duyệt đề xuất trí nhớ.
    pub fn decide_memory(&self, memory_id: i64, accept: bool) -> Result<()> {
        let project = self.decide_memory_inner(memory_id, accept)?;
        // Trí nhớ đổi: ghi lại `.strix/context.md` (sau khi nhả khoá DB).
        self.sync_project_context(project);
        Ok(())
    }

    fn decide_memory_inner(&self, memory_id: i64, accept: bool) -> Result<i64> {
        let conn = self.conn();
        let (project, status): (i64, String) = conn
            .query_row(
                "SELECT project_id, status FROM project_memory WHERE id=?1",
                [memory_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?
            .ok_or_else(|| anyhow!("không có m{memory_id}"))?;
        match (status.as_str(), accept) {
            ("proposed", true) => {
                conn.execute("UPDATE project_memory SET status='active', accepted_at=unixepoch() WHERE id=?1", [memory_id])?;
            }
            ("proposed", false) | ("remove_proposed", true) => {
                conn.execute("DELETE FROM project_memory WHERE id=?1", [memory_id])?;
            }
            ("remove_proposed", false) => {
                conn.execute(
                    "UPDATE project_memory SET status='active' WHERE id=?1",
                    [memory_id],
                )?;
            }
            _ => bail!("m{memory_id} không chờ duyệt"),
        }
        conn.execute(
            "UPDATE projects SET memory_version = memory_version + 1 WHERE id=?1",
            [project],
        )?;
        Ok(project)
    }

    pub fn digest(&self, key: &str, for_user: &str, for_agents: &str) -> Result<String> {
        let m = self.member(key)?;
        let conn = self.conn();
        let secretary: Option<i64> = conn.query_row(
            "SELECT secretary_member_id FROM rooms WHERE id=?1",
            [m.room_id],
            |r| r.get(0),
        )?;
        if secretary != Some(m.id) {
            bail!("chỉ thư ký của phòng được gọi hub_digest");
        }
        let upto: Option<i64> = conn.query_row(
            "SELECT max(id) FROM messages WHERE room_id=?1",
            [m.room_id],
            |r| r.get(0),
        )?;
        let from: Option<i64> = conn.query_row(
            "SELECT summary_upto_msg_id FROM rooms WHERE id=?1",
            [m.room_id],
            |r| r.get(0),
        )?;
        conn.execute(
            "INSERT INTO digests(room_id, kind, body, from_msg_id, upto_msg_id) VALUES (?1, 'digest', ?2, ?3, ?4)",
            params![m.room_id, for_user, from, upto],
        )?;
        conn.execute(
            "UPDATE rooms SET summary=?2, summary_upto_msg_id=?3, summary_version=summary_version+1 WHERE id=?1",
            params![m.room_id, for_agents, upto],
        )?;
        conn.execute(
            "UPDATE members SET read_upto_msg_id=?2 WHERE id=?1",
            params![m.id, upto],
        )?;
        conn.execute(
            "UPDATE inbox SET delivered_at=unixepoch() WHERE member_id=?1 AND delivered_at IS NULL",
            [m.id],
        )?;
        Ok("đã lưu bản tin và tóm tắt.".into())
    }

    pub fn digests(&self, code: &str) -> Result<Vec<serde_json::Value>> {
        let conn = self.conn();
        let rid = room_id(&conn, code)?;
        let mut stmt = conn.prepare("SELECT id, kind, question, body, upto_msg_id, created_at FROM digests WHERE room_id=?1 ORDER BY id")?;
        let rows = stmt
            .query_map([rid], |r| {
                Ok(serde_json::json!({"id": r.get::<_, i64>(0)?, "kind": r.get::<_, String>(1)?, "question": r.get::<_, Option<String>>(2)?,
                    "body": r.get::<_, String>(3)?, "upto": r.get::<_, Option<i64>>(4)?, "created_at": r.get::<_, i64>(5)?}))
            })?
            .collect::<Result<_, _>>()?;
        Ok(rows)
    }
}

impl Hub {
    /// Nội dung tab Memo: quyết định, ràng buộc, câu hỏi của phòng và trí nhớ dự án.
    pub fn memo(&self, code: &str) -> Result<serde_json::Value> {
        let conn = self.conn();
        let rid = room_id(&conn, code)?;
        let mut stmt = conn.prepare(
            "SELECT n.id, n.kind, n.text, n.resolved, n.created_at, m.label FROM room_notes n
             LEFT JOIN members m ON m.id = n.member_id WHERE n.room_id = ?1 ORDER BY n.id DESC",
        )?;
        let notes: Vec<serde_json::Value> = stmt
            .query_map([rid], |r| {
                Ok(serde_json::json!({"id": r.get::<_, i64>(0)?, "kind": r.get::<_, String>(1)?, "text": r.get::<_, String>(2)?,
                    "resolved": r.get::<_, i64>(3)? != 0, "created_at": r.get::<_, i64>(4)?, "by": r.get::<_, Option<String>>(5)?}))
            })?
            .collect::<Result<_, _>>()?;
        let mut stmt = conn.prepare(
            "SELECT pm.id, pm.kind, pm.text, pm.status, pm.created_at, sr.name FROM project_memory pm
             JOIN rooms r ON r.project_id = pm.project_id LEFT JOIN rooms sr ON sr.id = pm.source_room_id
             WHERE r.id = ?1 ORDER BY pm.status = 'active', pm.id DESC",
        )?;
        let memory: Vec<serde_json::Value> = stmt
            .query_map([rid], |r| {
                Ok(serde_json::json!({"id": r.get::<_, i64>(0)?, "kind": r.get::<_, String>(1)?, "text": r.get::<_, String>(2)?,
                    "status": r.get::<_, String>(3)?, "created_at": r.get::<_, i64>(4)?, "room": r.get::<_, Option<String>>(5)?}))
            })?
            .collect::<Result<_, _>>()?;
        Ok(serde_json::json!({"notes": notes, "memory": memory}))
    }
}

// ------------------------------------------------------------------ helpers

pub(crate) fn random_code(n: usize) -> String {
    const CHARS: &[u8] = b"abcdefghjkmnpqrstuvwxyz23456789";
    let mut rng = rand::rng();
    (0..n)
        .map(|_| CHARS[rng.random_range(0..CHARS.len())] as char)
        .collect()
}

pub(crate) fn app_display(app: &str) -> &str {
    match app {
        "claude_code" => "Claude Code",
        "gemini_cli" => "Gemini",
        "antigravity" => "Antigravity",
        other => other,
    }
}

/// Nhận link `http://127.0.0.1:7777/r/k7q2`, `/r/k7q2` hoặc chỉ `k7q2`.
pub fn parse_room_ref(s: &str) -> Result<String> {
    let s = s.trim();
    let s = s
        .split(['?', '#'])
        .next()
        .unwrap_or(s)
        .trim_end_matches('/');
    let code = s.rsplit('/').next().unwrap_or(s);
    if code.is_empty() || !code.chars().all(|c| c.is_ascii_alphanumeric()) {
        bail!("link phòng không hợp lệ: {s}");
    }
    Ok(code.to_ascii_lowercase())
}

fn upsert_project(conn: &Connection, folder: &str) -> Result<i64> {
    if let Some(id) = conn
        .query_row("SELECT id FROM projects WHERE folder=?1", [folder], |r| {
            r.get(0)
        })
        .optional()?
    {
        return Ok(id);
    }
    let name = folder
        .trim_end_matches(['/', '\\'])
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(folder);
    conn.execute(
        "INSERT INTO projects(name, folder) VALUES (?1, ?2)",
        params![name, folder],
    )?;
    Ok(conn.last_insert_rowid())
}

pub(crate) fn room_id(conn: &Connection, code: &str) -> Result<i64> {
    conn.query_row("SELECT id FROM rooms WHERE code=?1", [code], |r| r.get(0))
        .optional()?
        .ok_or_else(|| anyhow!("không có phòng {code}"))
}

const MEMBER_SELECT: &str = "SELECT m.id, m.room_id, m.label, m.app, m.role_id, ro.name, m.observer, m.read_upto_msg_id, m.session_key,
    m.summary_seen_version, m.memory_seen_version, m.status FROM members m LEFT JOIN roles ro ON ro.id = m.role_id";

fn row_member(r: &rusqlite::Row<'_>) -> rusqlite::Result<Member> {
    Ok(Member {
        id: r.get(0)?,
        room_id: r.get(1)?,
        label: r.get(2)?,
        app: r.get(3)?,
        role_id: r.get(4)?,
        role_name: r.get(5)?,
        observer: r.get::<_, i64>(6)? != 0,
        read_upto: r.get(7)?,
        key: r.get(8)?,
        summary_seen: r.get(9)?,
        memory_seen: r.get(10)?,
        status: r.get(11)?,
    })
}

pub(crate) fn find_member(conn: &Connection, key: &str) -> Result<Option<Member>> {
    Ok(conn
        .query_row(
            &format!("{MEMBER_SELECT} WHERE m.session_key = ?1 AND m.status != 'removed'"),
            [key],
            row_member,
        )
        .optional()?)
}

pub(crate) fn member_by_id(conn: &Connection, id: i64) -> Result<Member> {
    conn.query_row(
        &format!("{MEMBER_SELECT} WHERE m.id = ?1"),
        [id],
        row_member,
    )
    .optional()?
    .ok_or_else(|| anyhow!("không có thành viên {id}"))
}

pub(crate) fn insert_event(conn: &Connection, room_id: i64, body: &str) -> Result<i64> {
    conn.execute(
        "INSERT INTO messages(room_id, kind, body) VALUES (?1, 'event', ?2)",
        params![room_id, body],
    )?;
    Ok(conn.last_insert_rowid())
}

pub(crate) fn check_turn_limit(conn: &Connection, m: &Member) -> Result<()> {
    let (limit, used): (i64, i64) = conn.query_row(
        "SELECT r.turn_limit_per_hour, (SELECT count(*) FROM messages WHERE member_id=?1 AND created_at > unixepoch() - 3600)
         FROM rooms r WHERE r.id = ?2",
        params![m.id, m.room_id],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    if used >= limit {
        bail!(
            "bạn đã gửi {used} tin trong một giờ qua, chạm giới hạn {limit} của phòng. Dừng lại và chờ người dùng."
        );
    }
    Ok(())
}

struct RoomMember {
    id: i64,
    role: Option<String>,
    observer: bool,
}

fn room_members(conn: &Connection, room_id: i64) -> Result<Vec<RoomMember>> {
    let mut stmt = conn.prepare(
        "SELECT m.id, ro.name, m.observer FROM members m LEFT JOIN roles ro ON ro.id = m.role_id
         WHERE m.room_id = ?1 AND m.status != 'removed'",
    )?;
    let rows = stmt
        .query_map([room_id], |r| {
            Ok(RoomMember {
                id: r.get(0)?,
                role: r.get(1)?,
                observer: r.get::<_, i64>(2)? != 0,
            })
        })?
        .collect::<Result<_, _>>()?;
    Ok(rows)
}

/// Ghi tin và định tuyến. Trả về id tin và danh sách thành viên cần đánh thức.
///
/// - Tin của người dùng không gọi tên ai: đánh thức mọi thành viên có vai.
/// - Có `@vai`: chỉ đánh thức người giữ vai đó.
/// - Tin của agent: chỉ đánh thức người được gọi tên hoặc tác giả tin được trả lời.
/// - Người khác vẫn có dòng inbox (wake = 0) và đọc tin ở lượt sau.
pub(crate) fn post_inner(
    conn: &Connection,
    room_id: i64,
    sender: Option<&Member>,
    kind: &str,
    body: &str,
    reply_to: Option<i64>,
) -> Result<(i64, Vec<i64>)> {
    let members = room_members(conn, room_id)?;
    let mentions = text::mentions(body);
    let mentioned_role = |role: &Option<String>| {
        role.as_deref()
            .map(|r| mentions.iter().any(|m| text::same_name(m, r)))
            .unwrap_or(false)
    };
    let to_role_id: Option<i64> = match mentions.first() {
        Some(first) => conn
            .query_row(
                "SELECT id FROM roles WHERE lower(replace(name,' ',''))=lower(?1)",
                [first],
                |r| r.get(0),
            )
            .optional()?,
        None => None,
    };
    let reply_author: Option<i64> = match reply_to {
        Some(id) => conn
            .query_row(
                "SELECT member_id FROM messages WHERE id=?1 AND room_id=?2",
                params![id, room_id],
                |r| r.get(0),
            )
            .optional()?
            .flatten(),
        None => None,
    };
    conn.execute(
        "INSERT INTO messages(room_id, member_id, kind, role_name, to_role_id, reply_to_id, body, tokens) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        params![
            room_id,
            sender.map(|m| m.id),
            kind,
            sender.and_then(|m| m.role_name.clone()),
            to_role_id,
            reply_to,
            body,
            text::estimate_tokens(body) as i64
        ],
    )?;
    let msg_id = conn.last_insert_rowid();
    let mut woken = vec![];
    for rm in &members {
        if Some(rm.id) == sender.map(|m| m.id) {
            continue;
        }
        let wake = !rm.observer
            && rm.role.is_some()
            && match sender {
                None => mentions.is_empty() || mentioned_role(&rm.role),
                Some(_) => mentioned_role(&rm.role) || reply_author == Some(rm.id),
            };
        conn.execute(
            "INSERT INTO inbox(member_id, message_id, wake) VALUES (?1, ?2, ?3)",
            params![rm.id, msg_id, wake as i64],
        )?;
        if wake {
            woken.push(rm.id);
        }
    }
    conn.execute(
        "UPDATE rooms SET last_opened_at = unixepoch() WHERE id=?1 AND ?2",
        params![room_id, sender.is_none()],
    )?;
    Ok((msg_id, woken))
}

/// Ghi tin mà không đánh thức ai (đề xuất giao việc chờ duyệt).
fn post_inner_silent(
    conn: &Connection,
    room_id: i64,
    sender: Option<&Member>,
    kind: &str,
    body: &str,
) -> Result<(i64, ())> {
    conn.execute(
        "INSERT INTO messages(room_id, member_id, kind, role_name, body, tokens) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![room_id, sender.map(|m| m.id), kind, sender.and_then(|m| m.role_name.clone()), body, text::estimate_tokens(body) as i64],
    )?;
    let id = conn.last_insert_rowid();
    for rm in room_members(conn, room_id)? {
        if Some(rm.id) != sender.map(|m| m.id) {
            conn.execute(
                "INSERT INTO inbox(member_id, message_id, wake) VALUES (?1, ?2, 0)",
                params![rm.id, id],
            )?;
        }
    }
    Ok((id, ()))
}

fn approve_handoff(conn: &Connection, id: i64) -> Result<Vec<i64>> {
    let (room_id, role, brief): (i64, String, String) = conn.query_row(
        "SELECT h.room_id, ro.name, h.brief FROM handoffs h JOIN roles ro ON ro.id = h.to_role_id WHERE h.id=?1",
        [id],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )?;
    conn.execute(
        "UPDATE handoffs SET status='approved', decided_at=unixepoch() WHERE id=?1",
        [id],
    )?;
    let tag = role.replace(' ', "");
    let (_, woken) = post_inner(
        conn,
        room_id,
        None,
        "event",
        &format!("Giao việc cho @{tag}: {brief}"),
        None,
    )?;
    Ok(woken)
}

fn load_messages(
    conn: &Connection,
    room_id: i64,
    after: i64,
    exclude_member: Option<i64>,
) -> Result<Vec<MessageView>> {
    let mut stmt = conn.prepare(
        "SELECT m.id, m.kind, COALESCE(mb.label, CASE WHEN m.kind = 'event' THEN 'Hub' ELSE 'Bạn' END), m.role_name, m.body, m.reply_to_id, m.created_at
         FROM messages m LEFT JOIN members mb ON mb.id = m.member_id
         WHERE m.room_id = ?1 AND m.id > ?2 AND (?3 IS NULL OR m.member_id IS NULL OR m.member_id != ?3) ORDER BY m.id",
    )?;
    let rows = stmt
        .query_map(params![room_id, after, exclude_member], |r| {
            Ok(MessageView {
                id: r.get(0)?,
                kind: r.get(1)?,
                from: r.get(2)?,
                role: r.get(3)?,
                body: r.get(4)?,
                reply_to: r.get(5)?,
                created_at: r.get(6)?,
            })
        })?
        .collect::<Result<_, _>>()?;
    Ok(rows)
}

/// `member_id` thôi làm người ghi file (chuyển sang quan sát hoặc thư ký): bỏ chọn người
/// ghi, báo trong phòng và gửi lại phần đầu gói bối cảnh cho mọi người như `set_writer`.
fn clear_writer(conn: &Connection, room_id: i64, member_id: i64) -> Result<()> {
    let n = conn.execute(
        "UPDATE rooms SET writer_member_id=NULL WHERE id=?1 AND writer_member_id=?2",
        params![room_id, member_id],
    )?;
    if n > 0 {
        insert_event(
            conn,
            room_id,
            "Phòng không còn người ghi file riêng: mọi thành viên đều được ghi file (agent đang chạy dở áp dụng từ lượt sau).",
        )?;
        conn.execute(
            "UPDATE members SET summary_seen_version = -1 WHERE room_id = ?1 AND status != 'removed'",
            [room_id],
        )?;
    }
    Ok(())
}

/// Dựng gói bối cảnh cho thành viên rồi đánh dấu đã đọc.
///
/// `summary_seen_version = -1` nghĩa là thành viên cần nhận đủ gói (vừa vào,
/// vào lại hoặc vừa đổi vai); ngoài ra chỉ gửi phần đã đổi.
#[allow(clippy::type_complexity)]
fn briefing(conn: &Connection, m: &Member, joined: bool) -> Result<String> {
    let full = m.summary_seen < 0;
    let (code, name, goal, mode, summary, summary_version, writer, project_id, memory_version, is_writer): (
        String,
        String,
        String,
        String,
        String,
        i64,
        Option<String>,
        Option<i64>,
        Option<i64>,
        bool,
    ) = conn.query_row(
        "SELECT r.code, r.name, r.goal, r.mode, r.summary, r.summary_version,
                CASE WHEN r.writer_member_id = ?2 THEN NULL ELSE w.label END, r.project_id, p.memory_version,
                r.writer_member_id IS ?2
         FROM rooms r LEFT JOIN members w ON w.id = r.writer_member_id LEFT JOIN projects p ON p.id = r.project_id WHERE r.id=?1",
        params![m.room_id, m.id],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?, r.get(7)?, r.get(8)?, r.get(9)?)),
    )?;
    let memory_version = memory_version.unwrap_or(0);
    let mut out = String::new();

    if full {
        out.push_str(&format!(
            "PHÒNG {code} \"{name}\", chế độ {}\n",
            if mode == "auto" {
                "Tự động"
            } else {
                "Duyệt"
            }
        ));
        if !goal.is_empty() {
            out.push_str(&format!("Mục tiêu: {goal}\n"));
        }
        out.push_str(&format!(
            "Bạn: {} ({}), member_key = {}\n",
            m.role_name.as_deref().unwrap_or("chưa có vai"),
            m.label,
            m.key
        ));
        match writer.as_deref() {
            _ if is_writer => out.push_str("Người được ghi file: bạn\n"),
            Some(w) => out.push_str(&format!(
                "Người được ghi file: {w}. Bạn không sửa file dự án; gửi thay đổi cần làm cho {w}.\n"
            )),
            None => out.push_str("Người được ghi file: chưa chọn (ai cũng được ghi)\n"),
        }
        let mut stmt = conn.prepare(
            "SELECT mb.label, ro.name, mb.observer FROM members mb LEFT JOIN roles ro ON ro.id = mb.role_id
             WHERE mb.room_id=?1 AND mb.status != 'removed' AND mb.id != ?2 ORDER BY mb.id",
        )?;
        let others: Vec<String> = stmt
            .query_map(params![m.room_id, m.id], |r| {
                let label: String = r.get(0)?;
                let role: Option<String> = r.get(1)?;
                let obs: i64 = r.get(2)?;
                Ok(match (role, obs) {
                    (Some(role), _) => format!("{role} ({label})"),
                    (None, 1) => format!("{label}, quan sát"),
                    (None, _) => format!("{label}, chưa có vai"),
                })
            })?
            .collect::<Result<_, _>>()?;
        if !others.is_empty() {
            out.push_str(&format!("Thành viên khác: {}\n", others.join("; ")));
        }
        if let Some(role_id) = m.role_id {
            let instr: String = conn.query_row(
                "SELECT instructions FROM roles WHERE id=?1",
                [role_id],
                |r| r.get(0),
            )?;
            out.push_str(&format!("\n## Vai của bạn\n{instr}\n"));
        } else if !m.observer {
            out.push_str("\nBạn chưa có vai. Gọi hub_wait để chờ người dùng gán vai.\n");
        }
    }

    if project_id.is_some() && (full || memory_version > m.memory_seen) {
        let mut stmt = conn.prepare("SELECT id, kind, text FROM project_memory WHERE project_id=?1 AND status='active' ORDER BY id")?;
        let items: Vec<String> = stmt
            .query_map([project_id], |r| {
                Ok(format!(
                    "- m{} [{}] {}",
                    r.get::<_, i64>(0)?,
                    text::kind_vi(&r.get::<_, String>(1)?),
                    r.get::<_, String>(2)?
                ))
            })?
            .collect::<Result<_, _>>()?;
        if !items.is_empty() {
            out.push_str(&format!("\n## Trí nhớ dự án\n{}\n", items.join("\n")));
        }
    }
    if !summary.is_empty() && (full || summary_version > m.summary_seen) {
        out.push_str(&format!("\n## Tóm tắt phòng\n{summary}\n"));
    }
    if full {
        let mut stmt = conn.prepare(
            "SELECT id, kind, text FROM room_notes WHERE room_id=?1 AND resolved=0 ORDER BY id",
        )?;
        let notes: Vec<String> = stmt
            .query_map([m.room_id], |r| {
                Ok(format!(
                    "- #{} [{}] {}",
                    r.get::<_, i64>(0)?,
                    text::kind_vi(&r.get::<_, String>(1)?),
                    r.get::<_, String>(2)?
                ))
            })?
            .collect::<Result<_, _>>()?;
        if !notes.is_empty() {
            out.push_str(&format!("\n## Ghi chú mở\n{}\n", notes.join("\n")));
        }
    }

    // Tin mới: khi vừa vào phòng chỉ lấy từ sau tóm tắt; giữ trong ngân sách, mới nhất trước.
    let summary_upto: Option<i64> = conn.query_row(
        "SELECT summary_upto_msg_id FROM rooms WHERE id=?1",
        [m.room_id],
        |r| r.get(0),
    )?;
    let after = m
        .read_upto
        .or(if joined { summary_upto } else { None })
        .unwrap_or(0);
    let msgs = load_messages(conn, m.room_id, after, Some(m.id))?;
    let mut lines: Vec<String> = vec![];
    let mut used = 0usize;
    let mut dropped = 0usize;
    for msg in msgs.iter().rev() {
        let line = text::format_message(msg);
        let t = text::estimate_tokens(&line);
        if used + t > CONTEXT_BUDGET_TOKENS {
            dropped += 1;
            continue;
        }
        used += t;
        lines.push(line);
    }
    lines.reverse();
    if !lines.is_empty() {
        out.push_str(&format!(
            "\n## Tin mới ({})\n{}\n",
            lines.len(),
            lines.join("\n")
        ));
        if dropped > 0 {
            out.push_str(&format!(
                "({dropped} tin cũ hơn bị lược; dùng hub_search nếu cần.)\n"
            ));
        }
    } else if !full {
        out.push_str("Không có tin mới.\n");
    }

    let max_id: Option<i64> = conn.query_row(
        "SELECT max(id) FROM messages WHERE room_id=?1",
        [m.room_id],
        |r| r.get(0),
    )?;
    conn.execute(
        "UPDATE members SET read_upto_msg_id=?2, summary_seen_version=?3, memory_seen_version=?4 WHERE id=?1",
        params![m.id, max_id, summary_version, memory_version],
    )?;
    conn.execute(
        "UPDATE inbox SET delivered_at=unixepoch() WHERE member_id=?1 AND delivered_at IS NULL",
        [m.id],
    )?;
    Ok(out.trim_end().to_string())
}

// ---------------------------------------------------- kết nối và thư ký

impl Hub {
    /// Đánh dấu mất kết nối cho phiên nghe quá [`OFFLINE_AFTER_SECS`] không gọi Hub. Phiên
    /// Hub đã cho ngủ thì không gọi là đúng, nên giữ nguyên.
    /// Trả về số thành viên vừa bị đánh dấu.
    pub fn sweep_presence(&self) -> Result<usize> {
        let rooms: Vec<i64> = {
            let conn = self.conn();
            let mut stmt = conn.prepare(
                "SELECT id, room_id, label FROM members WHERE wake_mode = 'listen' AND slept_at IS NULL
                 AND status IN ('waiting_role', 'waiting', 'working') AND last_seen_at < unixepoch() - ?1",
            )?;
            let rows: Vec<(i64, i64, String)> = stmt
                .query_map([OFFLINE_AFTER_SECS], |r| {
                    Ok((r.get(0)?, r.get(1)?, r.get(2)?))
                })?
                .collect::<Result<_, _>>()?;
            for (id, room, label) in &rows {
                conn.execute("UPDATE members SET status = 'offline' WHERE id = ?1", [id])?;
                insert_event(&conn, *room, &format!("{label} mất kết nối."))?;
            }
            rows.iter().map(|r| r.1).collect()
        };
        for r in &rooms {
            self.call_secretary(SecretaryCall::Now(*r));
        }
        Ok(rooms.len())
    }

    /// Dọn dữ liệu cũ theo quyết định lưu trữ: yêu cầu quyền sau 90 ngày, dòng inbox đã giao
    /// sau 14 ngày. Không đụng nội dung trao đổi (`messages`, ghi chú, trí nhớ, tóm tắt).
    /// Trả về (số yêu cầu quyền, số dòng inbox) đã xoá.
    pub fn sweep_old_data(&self) -> Result<(usize, usize)> {
        let conn = self.conn();
        let requests = conn.execute(
            "DELETE FROM permission_requests WHERE created_at < unixepoch() - ?1",
            [PERMISSION_REQUEST_RETENTION_SECS],
        )?;
        let inbox = conn.execute(
            "DELETE FROM inbox WHERE delivered_at IS NOT NULL AND delivered_at < unixepoch() - ?1",
            [DELIVERED_INBOX_RETENTION_SECS],
        )?;
        Ok((requests, inbox))
    }

    /// Cho thành viên rời phòng. Biên bản giữ nguyên.
    pub fn remove_member(&self, member_id: i64) -> Result<()> {
        let conn = self.conn();
        let m = member_by_id(&conn, member_id)?;
        if m.status == "removed" {
            bail!("{} đã rời phòng", m.label);
        }
        remove_inner(&conn, &m)?;
        insert_event(&conn, m.room_id, &format!("{} đã rời phòng.", m.label))?;
        drop(conn);
        self.stop_agent(member_id);
        Ok(())
    }

    /// Lời mời thay phiên: phiên mới vào bằng link này nhận vai, quyền ghi file của
    /// thành viên cũ, và thành viên cũ rời phòng.
    pub fn replacement_invite(&self, member_id: i64) -> Result<String> {
        let conn = self.conn();
        let m = member_by_id(&conn, member_id)?;
        if m.status == "removed" {
            bail!("{} đã rời phòng", m.label);
        }
        let code: String =
            conn.query_row("SELECT code FROM rooms WHERE id = ?1", [m.room_id], |r| {
                r.get(0)
            })?;
        let token = format!("rk_{}", random_code(10));
        conn.execute(
            "INSERT INTO settings(key, value) VALUES (?1, ?2)",
            params![format!("replace:{token}"), member_id.to_string()],
        )?;
        let url = format!("{}/r/{code}?thay={token}", self.base_url);
        Ok(format!(
            "Thay {} trong phòng Strix: gọi công cụ hub_join với room_url = {url}, rồi làm theo hướng dẫn nó trả về.",
            m.label
        ))
    }

    /// Tin người dùng gõ ở ô nhắn: có `@vai` thì gửi thẳng vào phòng; không gọi tên
    /// ai thì gửi cho thư ký (nếu phòng có thư ký), thư ký trả lời hoặc tự bàn giao.
    /// Trả về ("ask" | "post", id).
    pub fn user_message(&self, code: &str, text: &str) -> Result<(&'static str, i64)> {
        let rid = room_id(&self.conn(), code)?;
        let has_secretary = self.secretary_job(rid)?.is_some();
        if text::mentions(text).is_empty() && has_secretary {
            Ok(("ask", self.ask(code, text)?))
        } else {
            Ok(("post", self.post_user(code, text)?))
        }
    }

    /// Người dùng hỏi thư ký. Chỉ người dùng và thư ký thấy câu hỏi này.
    pub fn ask(&self, code: &str, question: &str) -> Result<i64> {
        let question = question.trim();
        if question.is_empty() {
            bail!("câu hỏi trống");
        }
        let (id, rid) = {
            let conn = self.conn();
            let rid = room_id(&conn, code)?;
            conn.execute(
                "INSERT INTO digests(room_id, kind, question, body) VALUES (?1, 'answer', ?2, '')",
                params![rid, question],
            )?;
            (conn.last_insert_rowid(), rid)
        };
        self.call_secretary(SecretaryCall::Now(rid));
        Ok(id)
    }

    fn secretary(&self, key: &str) -> Result<Member> {
        let m = self.member(key)?;
        let sec: Option<i64> = self.conn().query_row(
            "SELECT secretary_member_id FROM rooms WHERE id = ?1",
            [m.room_id],
            |r| r.get(0),
        )?;
        if sec != Some(m.id) {
            bail!("chỉ thư ký của phòng được dùng công cụ này");
        }
        Ok(m)
    }

    /// Danh sách thành viên và trạng thái, gọn cho agent đọc.
    pub fn members_brief(&self, key: &str) -> Result<String> {
        let m = self.member(key)?;
        let conn = self.conn();
        let mut stmt = conn.prepare(
            "SELECT mb.id, ro.name, mb.label, mb.status, mb.app, mb.launched_by_hub, mb.wake_error, mb.slept_at IS NOT NULL
             FROM members mb LEFT JOIN roles ro ON ro.id = mb.role_id
             WHERE mb.room_id = ?1 AND mb.status != 'removed' ORDER BY mb.id",
        )?;
        let lines: Vec<String> = stmt
            .query_map([m.room_id], |r| {
                let id: i64 = r.get(0)?;
                let role: Option<String> = r.get(1)?;
                let label: String = r.get(2)?;
                let status: String = r.get(3)?;
                let app: String = r.get(4)?;
                let launched: bool = r.get(5)?;
                let wake_error: Option<String> = r.get(6)?;
                let asleep: bool = r.get(7)?;
                let kind = match (app.as_str(), launched) {
                    ("secretary", _) => "",
                    (_, true) => ", Strix mở",
                    (_, false) => ", nối từ cửa sổ",
                };
                let error = wake_error
                    .map(|e| format!(", lượt gần nhất hỏng: {}", crate::permissions::one_line(&e, 120)))
                    .unwrap_or_default();
                Ok(format!(
                    "#{id} {} ({label}{kind}): {}{error}",
                    role.as_deref().unwrap_or("chưa có vai"),
                    if asleep { "đang ngủ (đã ngừng nghe)" } else { status_vi(&status) }
                ))
            })?
            .collect::<Result<_, _>>()?;
        Ok(lines.join("\n"))
    }

    /// Các câu người dùng hỏi thư ký mà chưa được trả lời.
    pub fn pending_requests(&self, key: &str) -> Result<String> {
        let m = self.secretary(key)?;
        let conn = self.conn();
        let mut stmt = conn.prepare(
            "SELECT id, question FROM digests WHERE room_id = ?1 AND kind = 'answer' AND body = '' ORDER BY id",
        )?;
        let lines: Vec<String> = stmt
            .query_map([m.room_id], |r| {
                Ok(format!(
                    "r{}: {}",
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?
                ))
            })?
            .collect::<Result<_, _>>()?;
        Ok(if lines.is_empty() {
            "Không có yêu cầu nào đang chờ.".into()
        } else {
            lines.join("\n")
        })
    }

    pub fn answer_request(&self, key: &str, request_id: i64, text: &str) -> Result<String> {
        let m = self.secretary(key)?;
        let n = self.conn().execute(
            "UPDATE digests SET body = ?3 WHERE id = ?1 AND room_id = ?2 AND kind = 'answer'",
            params![request_id, m.room_id, text],
        )?;
        if n == 0 {
            bail!("không có yêu cầu r{request_id} trong phòng này");
        }
        Ok("đã trả lời.".into())
    }

    /// Thư ký giao việc thay người dùng. Cần số yêu cầu của người dùng.
    pub fn assign_for_user(
        &self,
        key: &str,
        request_id: i64,
        to_role: &str,
        task: &str,
    ) -> Result<String> {
        let m = self.secretary(key)?;
        check_request(&self.conn(), m.room_id, request_id)?;
        self.handoff_as(
            &m,
            to_role,
            &format!("{task} (theo yêu cầu r{request_id} của bạn)"),
            true,
        )
    }

    /// Thư ký gán vai thay người dùng. Cần số yêu cầu của người dùng.
    pub fn set_role_for_user(
        &self,
        key: &str,
        request_id: i64,
        member_id: i64,
        role: &str,
    ) -> Result<String> {
        let m = self.secretary(key)?;
        {
            let conn = self.conn();
            check_request(&conn, m.room_id, request_id)?;
            let target = member_by_id(&conn, member_id)?;
            if target.room_id != m.room_id || target.status == "removed" {
                bail!("thành viên #{member_id} không ở phòng này");
            }
            let template: Option<String> = conn
                .query_row(
                    "SELECT template_id FROM roles WHERE lower(name) = lower(?1)",
                    [role],
                    |r| r.get(0),
                )
                .optional()?
                .flatten();
            if template.as_deref() == Some(SECRETARY_TEMPLATE) {
                bail!("không gán vai thư ký qua thư ký");
            }
        }
        self.assign_role(member_id, Some(role))?;
        Ok(format!("đã gán vai {role} cho #{member_id}."))
    }

    /// Thư ký nối lại hoặc thay phiên một agent thay người dùng (#18). Cần số yêu cầu của
    /// người dùng. Agent Strix mở: mở lại với phiên mới (như nút Restart). Agent nối từ cửa
    /// sổ đã mất kết nối hoặc đang ngủ: Strix mở một agent cùng app, cùng vai thay nó (nhận cả quyền ghi
    /// file), agent cũ ra khỏi phòng. Agent cửa sổ còn kết nối thì không đụng tới: thư ký
    /// không cho agent đang làm rời phòng.
    pub fn reconnect_for_user(&self, key: &str, request_id: i64, member_id: i64) -> Result<String> {
        let s = self.secretary(key)?;
        // Khoá `resumed_at` trước khoá DB (cùng thứ tự với lượt agent khi ghi kết quả): mốc
        // mở lại được ghi trước khi nhả khoá DB, nên lượt hỏng đang kết thúc dở không ghi đè
        // lỗi vừa xoá.
        let mut resumed = self.resumed_at.lock().expect("resumed at");
        let conn = self.conn();
        // Kiểm tra và thay trong cùng một giao dịch, giữ khoá suốt: agent cũ không kịp kết
        // nối lại giữa chừng, và hai lần gọi không mở hai agent thay.
        let tx = conn.unchecked_transaction()?;
        check_request(&tx, s.room_id, request_id)?;
        let t = member_by_id(&tx, member_id)?;
        if t.room_id != s.room_id || t.status == "removed" {
            bail!("thành viên #{member_id} không ở phòng này");
        }
        if t.observer || t.app == "secretary" {
            bail!("chỉ nối lại agent làm việc, không nối thư ký hay người chỉ quan sát");
        }
        let (launched, wake_error, asleep): (bool, Option<String>, bool) = tx.query_row(
            "SELECT launched_by_hub, wake_error, slept_at IS NOT NULL FROM members WHERE id = ?1",
            [member_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )?;
        if launched {
            // Không mở lại agent đang có lượt chạy hoặc chờ chạy (kể cả lượt tự thử lại sau một
            // lượt hỏng): mở lại sẽ huỷ lượt đó và bỏ phiên. Vòng agent cần khoá DB để bắt đầu
            // lượt mới, nên lúc giữ giao dịch này không lượt nào chen vào được.
            let running = t.status == "working"
                || self.agent_runs.lock().expect("agent runs").contains_key(&member_id);
            if running {
                bail!(
                    "{} đang chạy một lượt; đợi lượt xong rồi hẵng nối lại.",
                    t.label
                );
            }
            // Chỉ mở lại agent đang hỏng: agent chạy bình thường mà mở lại thì mất cả phiên.
            if wake_error.is_none() && t.status != "offline" {
                bail!(
                    "{} đang chạy bình thường ({}); chỉ mở lại agent có lượt hỏng.",
                    t.label,
                    status_vi(&t.status)
                );
            }
            crate::agents::restart_in(&tx, member_id)?;
            resumed.insert(member_id, std::time::Instant::now());
            tx.commit()?;
            drop(conn);
            drop(resumed);
            self.wake_now.lock().expect("wake now").insert(member_id);
            return Ok(format!(
                "đã mở lại {} với phiên mới; nó đọc lại bối cảnh phòng ở lượt sau.",
                t.label
            ));
        }
        if t.status != "offline" && !asleep {
            bail!(
                "{} vẫn đang kết nối; chỉ thay agent nối từ cửa sổ khi nó đã mất kết nối hoặc đang ngủ.",
                t.label
            );
        }
        let Some(role) = t.role_name.clone() else {
            bail!(
                "{} chưa có vai nên không có gì để giao lại; người dùng có thể thêm agent mới.",
                t.label
            );
        };
        let provider =
            crate::agents::Provider::parse(&t.app).unwrap_or(crate::agents::Provider::Claude);
        let new_id =
            crate::agents::insert_launched_agent(&tx, s.room_id, provider, &role, None, None)?;
        transfer_member(&tx, &t, new_id)?;
        let new_label: String =
            tx.query_row("SELECT label FROM members WHERE id = ?1", [new_id], |r| r.get(0))?;
        tx.commit()?;
        let why = if asleep { "đang ngủ" } else { "mất kết nối" };
        Ok(format!(
            "{} {why} nên Strix đã mở {new_label} thay, nhận vai {role}.",
            t.label
        ))
    }

    /// Phòng cần một lượt thư ký không: có yêu cầu chờ hoặc có tin mới sau lần đọc trước.
    pub fn secretary_has_work(&self, room_id: i64) -> Result<bool> {
        let conn = self.conn();
        Ok(conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM digests WHERE room_id = ?1 AND kind = 'answer' AND body = '')
                 OR EXISTS(SELECT 1 FROM messages m JOIN rooms r ON r.id = m.room_id JOIN members s ON s.id = r.secretary_member_id
                           WHERE m.room_id = ?1 AND m.id > COALESCE(s.read_upto_msg_id, 0) AND (m.member_id IS NULL OR m.member_id != s.id))",
            [room_id],
            |r| r.get(0),
        )?)
    }

    /// Mã phòng và `member_key` của thư ký, nếu phòng có thư ký.
    pub fn secretary_job(&self, room_id: i64) -> Result<Option<(String, String)>> {
        let conn = self.conn();
        Ok(conn
            .query_row(
                "SELECT r.code, s.session_key FROM rooms r JOIN members s ON s.id = r.secretary_member_id
                 WHERE r.id = ?1 AND s.status != 'removed'",
                [room_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?)
    }

    pub fn event(&self, room_id: i64, text: &str) -> Result<()> {
        insert_event(&self.conn(), room_id, text)?;
        Ok(())
    }
}

fn status_vi(s: &str) -> &str {
    match s {
        "waiting_role" => "chờ chọn vai",
        "waiting" => "đang chờ",
        "working" => "đang làm",
        "offline" => "mất kết nối",
        "removed" => "đã rời phòng",
        other => other,
    }
}

fn check_request(conn: &Connection, room_id: i64, request_id: i64) -> Result<()> {
    let ok: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM digests WHERE id = ?1 AND room_id = ?2 AND kind = 'answer' AND created_at > unixepoch() - ?3)",
        params![request_id, room_id, REQUEST_TTL_SECS],
        |r| r.get(0),
    )?;
    if !ok {
        bail!(
            "r{request_id} không phải yêu cầu còn hiệu lực của người dùng trong phòng này. Thư ký chỉ giao việc theo lời người dùng."
        );
    }
    Ok(())
}

pub(crate) fn add_secretary(conn: &Connection, room_id: i64) -> Result<i64> {
    let role_id: i64 = conn.query_row(
        "SELECT id FROM roles WHERE template_id = ?1",
        [SECRETARY_TEMPLATE],
        |r| r.get(0),
    )?;
    conn.execute(
        "INSERT INTO members(room_id, app, label, session_key, role_id, observer, launched_by_hub, wake_mode, status, last_seen_at, summary_seen_version)
         VALUES (?1, 'secretary', 'Thư ký', ?2, ?3, 1, 1, 'resume', 'waiting', unixepoch(), -1)",
        params![room_id, format!("mk_{}", random_code(10)), role_id],
    )?;
    let id = conn.last_insert_rowid();
    conn.execute(
        "UPDATE rooms SET secretary_member_id = ?2 WHERE id = ?1",
        params![room_id, id],
    )?;
    Ok(id)
}

pub(crate) fn remove_inner(conn: &Connection, m: &Member) -> Result<()> {
    conn.execute(
        "UPDATE members SET status = 'removed' WHERE id = ?1",
        [m.id],
    )?;
    conn.execute(
        "DELETE FROM inbox WHERE member_id = ?1 AND delivered_at IS NULL",
        [m.id],
    )?;
    conn.execute(
        "UPDATE rooms SET writer_member_id = NULL WHERE writer_member_id = ?1",
        [m.id],
    )?;
    conn.execute(
        "UPDATE rooms SET secretary_member_id = NULL WHERE secretary_member_id = ?1",
        [m.id],
    )?;
    Ok(())
}

/// Lấy token thay phiên trong link mời, ví dụ `.../r/k7q2?thay=rk_abc`.
pub fn replace_token(link: &str) -> Option<String> {
    let query = link.split_once('?')?.1;
    query
        .split('&')
        .find_map(|kv| kv.strip_prefix("thay="))
        .filter(|t| {
            t.starts_with("rk_") && t.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        })
        .map(str::to_string)
}

/// Chuyển vai và quyền của thành viên cũ sang thành viên mới. Trả về false nếu token không còn dùng được.
fn take_replacement(conn: &Connection, room_id: i64, token: &str, new_id: i64) -> Result<bool> {
    let key = format!("replace:{token}");
    let old_id: Option<String> = conn
        .query_row("SELECT value FROM settings WHERE key = ?1", [&key], |r| {
            r.get(0)
        })
        .optional()?;
    conn.execute("DELETE FROM settings WHERE key = ?1", [&key])?;
    let Some(old_id) = old_id.and_then(|v| v.parse::<i64>().ok()) else {
        return Ok(false);
    };
    let old = member_by_id(conn, old_id)?;
    if old.room_id != room_id || old.status == "removed" {
        return Ok(false);
    }
    transfer_member(conn, &old, new_id)?;
    Ok(true)
}

/// Thành viên `new_id` thay `old`: nhận vai, quyền ghi file, chỗ thư ký và tin đang chờ;
/// `old` rời phòng.
fn transfer_member(conn: &Connection, old: &Member, new_id: i64) -> Result<()> {
    let room_id = old.room_id;
    // Tin đang giữ cho agent cũ (kể cả bàn giao) chuyển sang agent mới, để nó được đánh thức
    // và làm tiếp thay vì mất theo agent cũ. Tin agent mới đã có thì giữ dòng của nó.
    conn.execute(
        "UPDATE OR IGNORE inbox SET member_id = ?2 WHERE member_id = ?1 AND delivered_at IS NULL",
        params![old.id, new_id],
    )?;
    conn.execute(
        "UPDATE members SET role_id = ?2, observer = ?3,
         status = CASE WHEN ?2 IS NULL AND ?3 = 0 THEN 'waiting_role' ELSE 'waiting' END, summary_seen_version = -1 WHERE id = ?1",
        params![new_id, old.role_id, old.observer as i64],
    )?;
    conn.execute(
        "UPDATE rooms SET writer_member_id = ?2 WHERE writer_member_id = ?1",
        params![old.id, new_id],
    )?;
    conn.execute(
        "UPDATE rooms SET secretary_member_id = ?2 WHERE secretary_member_id = ?1",
        params![old.id, new_id],
    )?;
    remove_inner(conn, old)?;
    let new = member_by_id(conn, new_id)?;
    let role = old.role_name.as_deref().unwrap_or("không vai");
    insert_event(
        conn,
        room_id,
        &format!("{} thay {}, nhận vai {role}.", new.label, old.label),
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db;

    fn hub() -> Hub {
        Hub::new(db::open_in_memory().unwrap(), "http://127.0.0.1:7777")
    }

    fn join(h: &Hub, code: &str, app: &str) -> String {
        let out = h
            .join(JoinArgs {
                room: code,
                app,
                label: None,
                model: None,
                folder: None,
                member_key: None,
            })
            .unwrap();
        out.split("member_key = ")
            .nth(1)
            .unwrap()
            .lines()
            .next()
            .unwrap()
            .to_string()
    }

    fn id_of(h: &Hub, key: &str) -> i64 {
        h.member(key).unwrap().id
    }

    #[test]
    fn pin_and_recent_order() {
        let h = Hub::new(crate::db::open_in_memory().unwrap(), "http://x");
        let a = h.create_room("a", "", None, "review").unwrap().code;
        let b = h.create_room("b", "", None, "review").unwrap().code;
        let c = h.create_room("c", "", None, "review").unwrap().code;
        h.conn()
            .execute_batch("UPDATE rooms SET last_opened_at = id * 100, created_at = id * 100")
            .unwrap();
        let order = || -> Vec<(String, bool)> {
            h.list_rooms().unwrap().into_iter().map(|r| (r.name, r.pinned)).collect()
        };
        let names = || -> String { order().into_iter().map(|r| r.0).collect() };
        assert_eq!(names(), "cba");

        // Tin mới (kể cả không phải của người dùng) đưa phòng lên đầu.
        h.conn()
            .execute(
                "INSERT INTO messages(room_id, kind, body, created_at)
                 SELECT id, 'event', 'x', 1000 FROM rooms WHERE code = ?1",
                [&a],
            )
            .unwrap();
        assert_eq!(names(), "acb");

        h.set_pinned(&b, true).unwrap();
        assert_eq!(names(), "bac");
        assert!(order()[0].1);
        h.set_pinned(&b, false).unwrap();
        assert_eq!(names(), "acb");

        // Phòng đã đóng không hiện và không ghim được; mã sai cũng báo lỗi.
        h.conn()
            .execute("UPDATE rooms SET status = 'closed' WHERE code = ?1", [&c])
            .unwrap();
        assert!(h.set_pinned(&c, true).is_err());
        assert!(h.set_pinned("zzzz", true).is_err());
        assert_eq!(names(), "ab");
    }

    #[test]
    fn invite_link_parses() {
        assert_eq!(
            parse_room_ref("http://127.0.0.1:7777/r/K7Q2/").unwrap(),
            "k7q2"
        );
        assert_eq!(parse_room_ref("k7q2").unwrap(), "k7q2");
        assert!(parse_room_ref("http://x/r/k7 q2").is_err());
        assert!(parse_room_ref("").is_err());
    }

    #[test]
    fn routing_wakes_only_addressed_members() {
        let h = hub();
        let room = h
            .create_room(
                "Thanh toán",
                "Tách service",
                Some("C:/code/shop-api"),
                "review",
            )
            .unwrap();
        let arch = join(&h, &room.code, "claude_code");
        let coder = join(&h, &room.code, "claude_code");
        let rev = join(&h, &room.code, "antigravity");
        h.assign_role(id_of(&h, &arch), Some("Architect")).unwrap();
        h.assign_role(id_of(&h, &coder), Some("Coder")).unwrap();
        h.assign_role(id_of(&h, &rev), Some("Reviewer")).unwrap();
        for k in [&arch, &coder, &rev] {
            h.read(k).unwrap();
        }

        h.post_agent(&arch, "PLAN 1 PaymentService @Coder", None)
            .unwrap();
        assert!(h.has_wake(id_of(&h, &coder)).unwrap());
        assert!(!h.has_wake(id_of(&h, &rev)).unwrap());

        // Reviewer vẫn đọc được tin ở lượt sau
        let r = h.read(&rev).unwrap();
        assert!(r.contains("PLAN 1 PaymentService"), "{r}");

        // Tin của người dùng không gọi tên: cả phòng thức
        h.read(&coder).unwrap();
        h.post_user(&room.code, "Giữ nguyên API cũ").unwrap();
        for k in [&arch, &coder, &rev] {
            assert!(h.has_wake(id_of(&h, k)).unwrap());
        }
    }

    #[test]
    fn long_message_is_refused_and_no_role_cannot_post() {
        let h = hub();
        let room = h.create_room("R", "", None, "review").unwrap();
        let k = join(&h, &room.code, "claude_code");
        assert!(
            h.post_agent(&k, "hi", None)
                .unwrap_err()
                .to_string()
                .contains("chưa có vai")
        );
        h.assign_role(id_of(&h, &k), Some("Coder")).unwrap();
        let long = "x".repeat(MAX_MESSAGE_TOKENS * 4);
        assert!(
            h.post_agent(&k, &long, None)
                .unwrap_err()
                .to_string()
                .contains("file")
        );
    }

    #[test]
    fn handoff_needs_approval_in_review_mode() {
        let h = hub();
        let room = h.create_room("R", "", None, "review").unwrap();
        let a = join(&h, &room.code, "claude_code");
        let t = join(&h, &room.code, "claude_code");
        h.assign_role(id_of(&h, &a), Some("Architect")).unwrap();
        h.assign_role(id_of(&h, &t), Some("Tester")).unwrap();
        h.read(&t).unwrap();
        h.handoff(&a, "Tester", "viết test hoàn tiền").unwrap();
        assert!(!h.has_wake(id_of(&h, &t)).unwrap());
        let id = h.handoffs(&room.code).unwrap()[0].id;
        h.decide_handoff(id, true).unwrap();
        assert!(h.has_wake(id_of(&h, &t)).unwrap());
        assert!(h.read(&t).unwrap().contains("Giao việc cho @Tester"));
    }

    #[test]
    fn summary_is_sent_only_when_changed() {
        let h = hub();
        let room = h.create_room("R", "", Some("/tmp/p"), "review").unwrap();
        let s = join(&h, &room.code, "claude_code");
        let c = join(&h, &room.code, "claude_code");
        h.assign_role(id_of(&h, &s), Some("Thư ký")).unwrap();
        h.assign_role(id_of(&h, &c), Some("Coder")).unwrap();
        h.read(&c).unwrap();
        h.digest(&s, "Bản tin", "TÓM TẮT-1").unwrap();
        assert!(h.read(&c).unwrap().contains("TÓM TẮT-1"));
        assert!(!h.read(&c).unwrap().contains("TÓM TẮT-1"));
        assert!(h.digest(&c, "x", "y").is_err());
    }

    #[test]
    fn memory_flow_and_search() {
        let h = hub();
        let room = h.create_room("R", "", Some("/tmp/shop"), "review").unwrap();
        let c = join(&h, &room.code, "claude_code");
        h.assign_role(id_of(&h, &c), Some("Coder")).unwrap();
        h.read(&c).unwrap();
        let out = h
            .remember(&c, "decision", "Dùng Postgres cho đơn hàng")
            .unwrap();
        let mid: i64 = out
            .trim_start_matches("đã đề xuất m")
            .split(';')
            .next()
            .unwrap()
            .parse()
            .unwrap();
        h.decide_memory(mid, true).unwrap();
        assert!(h.read(&c).unwrap().contains("Postgres"));
        h.post_user(&room.code, "Thanh toán bằng thẻ").unwrap();
        let found = h.search(&c, "thanh toan", 5).unwrap();
        assert!(found.contains("thẻ"), "{found}");
        assert!(h.search(&c, "postgres", 5).unwrap().contains("trí nhớ"));
    }

    #[tokio::test]
    async fn wait_returns_when_woken() {
        let h = Arc::new(hub());
        let room = h.create_room("R", "", None, "review").unwrap();
        let c = join(&h, &room.code, "claude_code");
        h.assign_role(id_of(&h, &c), Some("Coder")).unwrap();
        h.read(&c).unwrap();
        let h2 = h.clone();
        let code = room.code.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(100)).await;
            h2.post_user(&code, "@Coder làm bước 2").unwrap();
        });
        let got = h.wait(&c, 5).await.unwrap();
        assert!(got.contains("làm bước 2"), "{got}");
        let none = h.wait(&c, 1).await.unwrap();
        assert!(none.contains("Chưa có tin"));
    }

    #[test]
    fn rejoin_with_key_keeps_member() {
        let h = hub();
        let room = h.create_room("R", "", None, "review").unwrap();
        let k = join(&h, &room.code, "claude_code");
        let out = h
            .join(JoinArgs {
                room: &room.code,
                app: "claude_code",
                label: None,
                model: None,
                folder: None,
                member_key: Some(&k),
            })
            .unwrap();
        assert!(out.contains(&k));
        assert_eq!(h.members(&room.code).unwrap().len(), 1);
    }
    #[test]
    fn offline_members_are_marked_and_come_back() {
        let h = hub();
        let room = h.create_room("R", "", None, "review").unwrap();
        let k = join(&h, &room.code, "claude_code");
        let id = id_of(&h, &k);
        h.conn()
            .execute(
                "UPDATE members SET last_seen_at = unixepoch() - 600 WHERE id = ?1",
                [id],
            )
            .unwrap();
        assert_eq!(h.sweep_presence().unwrap(), 1);
        assert_eq!(h.members(&room.code).unwrap()[0].status, "offline");
        h.read(&k).unwrap();
        assert_ne!(h.members(&room.code).unwrap()[0].status, "offline");
        let log = h.messages(&room.code, 0).unwrap();
        assert!(log.iter().any(|m| m.body.contains("mất kết nối")));
        assert!(log.iter().any(|m| m.body.contains("đã kết nối lại")));
    }

    /// Giả lập thời gian: vòng chờ bắt đầu từ `secs` giây trước và chưa đứt quãng.
    fn idle_for(h: &Hub, id: i64, secs: i64) {
        h.conn()
            .execute(
                "UPDATE members SET idle_since = unixepoch() - ?2, last_seen_at = unixepoch() WHERE id = ?1",
                params![id, secs],
            )
            .unwrap();
    }

    fn view(h: &Hub, code: &str, id: i64) -> MemberView {
        h.members(code).unwrap().into_iter().find(|m| m.id == id).unwrap()
    }

    #[tokio::test]
    async fn idle_window_session_is_put_to_sleep() {
        let h = hub();
        let room = h.create_room("R", "", None, "review").unwrap();
        let k = join(&h, &room.code, "claude_code");
        let id = id_of(&h, &k);

        // Chưa có vai: đang chờ người dùng, không cho ngủ.
        idle_for(&h, id, IDLE_WINDOW_SECS + 60);
        assert!(h.wait(&k, 1).await.unwrap().contains("Chưa có tin"));

        h.assign_role(id, Some("Coder")).unwrap();
        h.read(&k).unwrap();
        // Chưa quá 15 phút thì vẫn nghe tiếp.
        assert!(h.wait(&k, 1).await.unwrap().contains("Chưa có tin"));
        idle_for(&h, id, IDLE_WINDOW_SECS - 60);
        assert!(h.wait(&k, 1).await.unwrap().contains("Chưa có tin"));

        // Quá 15 phút: bảo ngừng nghe, hiện đang ngủ, một dòng trong phòng.
        idle_for(&h, id, IDLE_WINDOW_SECS + 60);
        let stop = h.wait(&k, 1).await.unwrap();
        assert!(stop.contains("Ngừng nghe") && stop.contains(&k), "{stop}");
        let m = view(&h, &room.code, id);
        assert!(m.asleep);
        assert_eq!(m.status, "waiting");
        let lines = |h: &Hub| {
            h.messages(&room.code, 0)
                .unwrap()
                .iter()
                .filter(|m| m.body.contains("chuyển sang ngủ"))
                .count()
        };
        assert_eq!(lines(&h), 1);

        // Đang ngủ thì không bị tính là mất kết nối, tin vẫn được giữ.
        h.conn()
            .execute("UPDATE members SET last_seen_at = unixepoch() - 3600 WHERE id = ?1", [id])
            .unwrap();
        assert_eq!(h.sweep_presence().unwrap(), 0);
        h.post_user(&room.code, "@Coder sửa lỗi đăng nhập").unwrap();
        assert!(h.has_wake(id).unwrap());
        assert!(view(&h, &room.code, id).asleep);

        // Gọi lại Hub: trở lại bình thường, nhận tin đã giữ.
        assert!(h.wait(&k, 1).await.unwrap().contains("sửa lỗi đăng nhập"));
        assert!(!view(&h, &room.code, id).asleep);
        assert!(h.wait(&k, 1).await.unwrap().contains("Chưa có tin"));
        assert_eq!(lines(&h), 1);
    }

    #[tokio::test]
    async fn idle_clock_restarts_after_work() {
        let h = hub();
        let room = h.create_room("R", "", None, "review").unwrap();
        let k = join(&h, &room.code, "claude_code");
        let id = id_of(&h, &k);
        h.assign_role(id, Some("Coder")).unwrap();
        h.read(&k).unwrap();

        // Công cụ khác hub_wait: đồng hồ tính lại.
        idle_for(&h, id, IDLE_WINDOW_SECS + 60);
        h.status(&k, "working").unwrap();
        assert!(h.wait(&k, 1).await.unwrap().contains("Chưa có tin"));

        // Vòng chờ đứt quãng (làm việc trong cửa sổ mà không gọi Hub): cũng tính lại.
        idle_for(&h, id, IDLE_WINDOW_SECS + 60);
        h.conn()
            .execute("UPDATE members SET last_seen_at = unixepoch() - 600 WHERE id = ?1", [id])
            .unwrap();
        assert!(h.wait(&k, 1).await.unwrap().contains("Chưa có tin"));

        // Có việc đúng lúc hết hạn: nhận việc chứ không ngủ.
        idle_for(&h, id, IDLE_WINDOW_SECS + 60);
        h.post_user(&room.code, "@Coder bước 2").unwrap();
        assert!(h.wait(&k, 1).await.unwrap().contains("bước 2"));
        assert!(h.wait(&k, 1).await.unwrap().contains("Chưa có tin"));

        // Đang chờ người dùng duyệt quyền: Hub đã hẹn đánh thức nên cứ nghe.
        h.request_permission(&k, "Bash", "cargo test", None).unwrap();
        idle_for(&h, id, IDLE_WINDOW_SECS + 60);
        assert!(h.wait(&k, 1).await.unwrap().contains("Chưa có tin"));
        assert!(!view(&h, &room.code, id).asleep);
    }

    #[tokio::test]
    async fn pending_handoff_keeps_both_sides_listening() {
        let h = hub();
        let room = h.create_room("R", "", None, "review").unwrap();
        let from = join(&h, &room.code, "claude_code");
        let to = join(&h, &room.code, "claude_code");
        let (fid, tid) = (id_of(&h, &from), id_of(&h, &to));
        h.assign_role(fid, Some("Coder")).unwrap();
        h.assign_role(tid, Some("Reviewer")).unwrap();
        h.read(&from).unwrap();
        h.conn()
            .execute(
                "INSERT INTO handoffs(room_id, message_id, from_member_id, to_role_id, brief)
                 SELECT room_id, (SELECT MAX(id) FROM messages), ?1, role_id, 'soát' FROM members WHERE id = ?2",
                params![fid, tid],
            )
            .unwrap();
        h.read(&to).unwrap();
        for (key, id) in [(&from, fid), (&to, tid)] {
            idle_for(&h, id, IDLE_WINDOW_SECS + 60);
            assert!(h.wait(key, 1).await.unwrap().contains("Chưa có tin"));
            assert!(!view(&h, &room.code, id).asleep);
        }
        // Đề xuất đã quyết định thì không còn giữ ai.
        h.conn().execute("UPDATE handoffs SET status = 'declined'", []).unwrap();
        idle_for(&h, fid, IDLE_WINDOW_SECS + 60);
        assert!(h.wait(&from, 1).await.unwrap().contains("Ngừng nghe"));
    }

    #[tokio::test]
    async fn window_waiting_for_a_reply_stays_awake() {
        let h = hub();
        let room = h.create_room("R", "", None, "review").unwrap();
        let from = join(&h, &room.code, "claude_code");
        let to = join(&h, &room.code, "claude_code");
        let (fid, tid) = (id_of(&h, &from), id_of(&h, &to));
        h.assign_role(fid, Some("Coder")).unwrap();
        h.assign_role(tid, Some("Reviewer")).unwrap();
        h.read(&from).unwrap();
        let age = |secs: i64| {
            h.conn()
                .execute("UPDATE messages SET created_at = unixepoch() - ?1 WHERE member_id = ?2", params![secs, fid])
                .unwrap();
        };
        for body in ["@Reviewer soát giúp", "ASK dùng cổng nào?"] {
            h.post_agent(&from, body, None).unwrap();
            idle_for(&h, fid, IDLE_WINDOW_SECS + 60);
            assert!(h.wait(&from, 1).await.unwrap().contains("Chưa có tin"), "{body}");
            assert!(!view(&h, &room.code, fid).asleep);
        }

        // Có trả lời rồi thì không còn chờ.
        h.post_user(&room.code, "@Coder cổng 7777").unwrap();
        h.read(&from).unwrap();
        idle_for(&h, fid, IDLE_WINDOW_SECS + 60);
        assert!(h.wait(&from, 1).await.unwrap().contains("Ngừng nghe"));

        // Không ai trả lời quá lâu thì vẫn ngủ.
        h.read(&from).unwrap();
        h.post_agent(&from, "@Reviewer còn đó không", None).unwrap();
        age(REPLY_WAIT_SECS + 60);
        idle_for(&h, fid, IDLE_WINDOW_SECS + 60);
        assert!(h.wait(&from, 1).await.unwrap().contains("Ngừng nghe"));
    }

    #[tokio::test]
    async fn late_approved_handoff_waits_from_the_decision() {
        let h = hub();
        let room = h.create_room("R", "", None, "review").unwrap();
        let from = join(&h, &room.code, "claude_code");
        let to = join(&h, &room.code, "claude_code");
        let (fid, tid) = (id_of(&h, &from), id_of(&h, &to));
        h.assign_role(fid, Some("Coder")).unwrap();
        h.assign_role(tid, Some("Reviewer")).unwrap();
        h.read(&from).unwrap();
        h.handoff(&from, "Reviewer", "soát").unwrap();
        // Đề xuất từ lâu, vừa mới được duyệt: bên giao vẫn chờ kết quả.
        h.conn()
            .execute("UPDATE messages SET created_at = unixepoch() - ?1", [REPLY_WAIT_SECS + 600])
            .unwrap();
        let hid: i64 = h.conn().query_row("SELECT id FROM handoffs", [], |r| r.get(0)).unwrap();
        h.decide_handoff(hid, true).unwrap();
        idle_for(&h, fid, IDLE_WINDOW_SECS + 60);
        assert!(h.wait(&from, 1).await.unwrap().contains("Chưa có tin"));
        // Duyệt đã quá lâu mà không có trả lời thì ngủ.
        h.conn()
            .execute("UPDATE handoffs SET decided_at = unixepoch() - ?1", [REPLY_WAIT_SECS + 60])
            .unwrap();
        idle_for(&h, fid, IDLE_WINDOW_SECS + 60);
        assert!(h.wait(&from, 1).await.unwrap().contains("Ngừng nghe"));
    }

    #[tokio::test]
    async fn sleeping_window_can_resume_or_be_replaced() {
        let h = hub();
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        h.enable_secretary(tx);
        let room = h.create_room("R", "việc", Some("/tmp/shop"), "review").unwrap();
        let (_, sk) = h.secretary_job(room.id).unwrap().unwrap();
        let sid = id_of(&h, &sk);
        let k = join(&h, &room.code, "claude_code");
        let id = id_of(&h, &k);
        h.assign_role(id, Some("Coder")).unwrap();
        h.read(&k).unwrap();
        let lid = h
            .launch_agent(&room.code, crate::agents::Provider::Claude, "Tester", None, None)
            .unwrap();
        let lk: String = h
            .conn()
            .query_row("SELECT session_key FROM members WHERE id = ?1", [lid], |r| r.get(0))
            .unwrap();
        h.read(&lk).unwrap();

        // Agent Strix mở và thư ký không bị ảnh hưởng.
        for (key, mid) in [(&lk, lid), (&sk, sid)] {
            h.read(key).unwrap();
            h.conn()
                .execute("UPDATE inbox SET delivered_at = unixepoch() WHERE member_id = ?1", [mid])
                .unwrap();
            idle_for(&h, mid, IDLE_WINDOW_SECS + 60);
            assert!(h.wait(key, 1).await.unwrap().contains("Chưa có tin"));
            assert!(!view(&h, &room.code, mid).asleep);
        }

        idle_for(&h, id, IDLE_WINDOW_SECS + 60);
        assert!(h.wait(&k, 1).await.unwrap().contains("Ngừng nghe"));
        assert!(h.members_brief(&sk).unwrap().contains("đang ngủ"));

        // Resume: lời nhắn vào lại; vào lại bằng member_key thì hết ngủ.
        let text = h.resume_agent(id).unwrap().unwrap();
        assert!(text.contains(&k), "{text}");
        h.join(JoinArgs {
            room: &room.code,
            app: "claude_code",
            label: None,
            model: None,
            folder: None,
            member_key: Some(&k),
        })
        .unwrap();
        assert!(!view(&h, &room.code, id).asleep);

        // Ngủ lại rồi nhờ thư ký thay: được như agent cửa sổ mất kết nối.
        assert!(h.wait(&k, 1).await.unwrap().contains("Chưa có tin"));
        idle_for(&h, id, IDLE_WINDOW_SECS + 60);
        assert!(h.wait(&k, 1).await.unwrap().contains("Ngừng nghe"));
        let rid = h.ask(&room.code, "thay Coder").unwrap();
        let out = h.reconnect_for_user(&sk, rid, id).unwrap();
        assert!(out.contains("đang ngủ") && out.contains("nhận vai Coder"), "{out}");
    }

    #[test]
    fn secretary_reconnects_only_on_request() {
        let h = hub();
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        h.enable_secretary(tx);
        let room = h.create_room("R", "việc", Some("/tmp/shop"), "review").unwrap();
        let (_, sk) = h.secretary_job(room.id).unwrap().unwrap();
        let w = join(&h, &room.code, "antigravity");
        let wid = id_of(&h, &w);
        h.assign_role(wid, Some("Coder")).unwrap();
        h.set_writer(&room.code, Some(wid)).unwrap();
        let lid = h
            .launch_agent(&room.code, crate::agents::Provider::Claude, "Tester", None, None)
            .unwrap();
        let sid = id_of(&h, &sk);

        // Không có yêu cầu của người dùng thì không làm gì.
        assert!(h.reconnect_for_user(&sk, 999, wid).is_err());
        let rid = h.ask(&room.code, "nối lại Coder và Tester").unwrap();
        // Không nối thư ký; agent cửa sổ còn kết nối thì không đụng tới.
        assert!(h.reconnect_for_user(&sk, rid, sid).is_err());
        let e = h.reconnect_for_user(&sk, rid, wid).unwrap_err().to_string();
        assert!(e.contains("vẫn đang kết nối"), "{e}");
        assert!(h.members_brief(&sk).unwrap().contains("nối từ cửa sổ"));

        // Agent Strix mở chạy bình thường: không mở lại (mất lượt đang làm).
        let e = h.reconnect_for_user(&sk, rid, lid).unwrap_err().to_string();
        assert!(e.contains("đang chạy bình thường"), "{e}");
        // Lượt hỏng rồi đang tự thử lại một lượt mới: không huỷ lượt đó.
        h.conn()
            .execute("UPDATE members SET wake_error = 'hết hạn mức', status = 'working' WHERE id = ?1", [lid])
            .unwrap();
        let e = h.reconnect_for_user(&sk, rid, lid).unwrap_err().to_string();
        assert!(e.contains("đang chạy một lượt"), "{e}");
        h.conn()
            .execute("UPDATE members SET status = 'waiting' WHERE id = ?1", [lid])
            .unwrap();
        h.agent_runs
            .lock()
            .unwrap()
            .insert(lid, tokio_util::sync::CancellationToken::new());
        let e = h.reconnect_for_user(&sk, rid, lid).unwrap_err().to_string();
        assert!(e.contains("đang chạy một lượt"), "{e}");
        h.agent_runs.lock().unwrap().remove(&lid);
        // Lượt hỏng, không có lượt nào đang chạy: mở lại với phiên mới.
        assert!(h.members_brief(&sk).unwrap().contains("lượt gần nhất hỏng: hết hạn mức"));
        assert!(h.reconnect_for_user(&sk, rid, lid).unwrap().contains("phiên mới"));
        let wake_error: Option<String> = h
            .conn()
            .query_row("SELECT wake_error FROM members WHERE id = ?1", [lid], |r| r.get(0))
            .unwrap();
        assert!(wake_error.is_none());

        // Agent cửa sổ mất kết nối: Strix mở agent cùng app, cùng vai thay nó, kèm quyền ghi.
        h.conn()
            .execute("UPDATE members SET status = 'offline' WHERE id = ?1", [wid])
            .unwrap();
        // Tin gửi khi agent cũ mất kết nối được chuyển cho agent thay, đánh thức nó.
        h.post_user(&room.code, "@Coder sửa lỗi đăng nhập").unwrap();
        let out = h.reconnect_for_user(&sk, rid, wid).unwrap();
        assert!(out.contains("nhận vai Coder"), "{out}");
        let ms = h.members(&room.code).unwrap();
        assert!(!ms.iter().any(|m| m.id == wid));
        let new = ms.iter().find(|m| m.role.as_deref() == Some("Coder")).unwrap();
        assert_eq!(new.app, "antigravity");
        assert!(new.launched && new.writer);
        assert!(h.has_wake(new.id).unwrap());
        // Gọi lại cho agent đã được thay: không mở thêm agent thứ hai.
        assert!(h.reconnect_for_user(&sk, rid, wid).is_err());
        let coders = h.members(&room.code).unwrap().into_iter().filter(|m| m.role.as_deref() == Some("Coder")).count();
        assert_eq!(coders, 1);

        // Người chỉ quan sát và agent chưa có vai: không thay.
        let o = join(&h, &room.code, "claude_code");
        let oid = id_of(&h, &o);
        h.assign_role(oid, None).unwrap();
        let n = join(&h, &room.code, "antigravity");
        let nid = id_of(&h, &n);
        h.conn()
            .execute("UPDATE members SET status = 'offline' WHERE id IN (?1, ?2)", [oid, nid])
            .unwrap();
        let e = h.reconnect_for_user(&sk, rid, oid).unwrap_err().to_string();
        assert!(e.contains("quan sát"), "{e}");
        let e = h.reconnect_for_user(&sk, rid, nid).unwrap_err().to_string();
        assert!(e.contains("chưa có vai"), "{e}");
        // Dòng cũ có app gemini_cli được thay bằng Antigravity, như Provider::parse.
        h.assign_role(nid, Some("Reviewer")).unwrap();
        h.conn()
            .execute("UPDATE members SET status = 'offline', app = 'gemini_cli' WHERE id = ?1", [nid])
            .unwrap();
        h.reconnect_for_user(&sk, rid, nid).unwrap();
        let ms = h.members(&room.code).unwrap();
        let rv = ms.iter().find(|m| m.role.as_deref() == Some("Reviewer")).unwrap();
        assert_eq!(rv.app, "antigravity");
    }

    #[test]
    fn resume_keeps_the_old_session() {
        let h = hub();
        let room = h.create_room("R", "", Some("/tmp/shop"), "review").unwrap();
        let lid = h
            .launch_agent(&room.code, crate::agents::Provider::Claude, "Coder", None, None)
            .unwrap();
        let session: Option<String> = h
            .conn()
            .query_row("SELECT cli_session_id FROM members WHERE id = ?1", [lid], |r| r.get(0))
            .unwrap();
        assert!(session.is_some());
        h.conn()
            .execute("UPDATE members SET wake_error = 'hết hạn mức', wake_error_at = 1 WHERE id = ?1", [lid])
            .unwrap();
        let run = tokio_util::sync::CancellationToken::new();
        h.agent_runs.lock().unwrap().insert(lid, run.clone());

        // Agent Strix mở: dừng lượt đang chạy, xoá lỗi, giữ phiên, chạy lại ngay.
        assert_eq!(h.resume_agent(lid).unwrap(), None);
        assert!(run.is_cancelled());
        let (after, err): (Option<String>, Option<String>) = h
            .conn()
            .query_row("SELECT cli_session_id, wake_error FROM members WHERE id = ?1", [lid], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .unwrap();
        assert_eq!(after, session);
        assert!(err.is_none());
        assert!(h.wake_now.lock().unwrap().contains(&lid));
        let events: String = h
            .conn()
            .query_row("SELECT group_concat(body, '|') FROM messages WHERE room_id = ?1", [room.id], |r| r.get(0))
            .unwrap();
        assert!(events.contains("tiếp tục phiên cũ"), "{events}");

        // Agent cửa sổ: nhận lời nhắn có member_key, dán vào là vào lại đúng thành viên cũ.
        let w = join(&h, &room.code, "antigravity");
        let wid = id_of(&h, &w);
        h.assign_role(wid, Some("Tester")).unwrap();
        h.conn()
            .execute("UPDATE members SET status = 'offline' WHERE id = ?1", [wid])
            .unwrap();
        let text = h.resume_agent(wid).unwrap().unwrap();
        assert!(text.contains(&w), "{text}");
        let url = text.split("room_url = ").nth(1).unwrap().split(' ').next().unwrap();
        h.join(JoinArgs {
            room: url,
            app: "antigravity",
            label: None,
            model: None,
            folder: None,
            member_key: Some(&w),
        })
        .unwrap();
        let m = h.members(&room.code).unwrap().into_iter().find(|m| m.id == wid).unwrap();
        assert_eq!(m.status, "waiting");
        assert_eq!(m.role.as_deref(), Some("Tester"));

        // Đã rời phòng thì không mở lại.
        h.remove_member(wid).unwrap();
        assert!(h.resume_agent(wid).is_err());

        // Agent chưa có phiên: vẫn mở lại, báo lượt này mở phiên mới, và được đánh thức dù
        // không còn tin nào chờ.
        let aid = h
            .launch_agent(&room.code, crate::agents::Provider::Antigravity, "Reviewer", None, None)
            .unwrap();
        h.conn()
            .execute("UPDATE members SET cli_session_id = NULL WHERE id = ?1", [aid])
            .unwrap();
        h.conn()
            .execute("UPDATE inbox SET delivered_at = unixepoch() WHERE member_id = ?1", [aid])
            .unwrap();
        assert!(!h.has_wake(aid).unwrap());
        assert_eq!(h.resume_agent(aid).unwrap(), None);
        assert!(h.has_wake(aid).unwrap());
        let last: String = h
            .conn()
            .query_row("SELECT body FROM messages WHERE room_id = ?1 ORDER BY id DESC LIMIT 1", [room.id], |r| r.get(0))
            .unwrap();
        assert!(last.contains("chưa có phiên cũ"), "{last}");

        // Thư ký không cần mở lại.
        let (_, sk) = {
            let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
            h.enable_secretary(tx);
            h.set_secretary(&room.code, true).unwrap();
            h.secretary_job(room.id).unwrap().unwrap()
        };
        assert!(h.resume_agent(id_of(&h, &sk)).is_err());
    }

    #[test]
    fn replacement_moves_role_and_writer() {
        let h = hub();
        let room = h.create_room("R", "", None, "review").unwrap();
        let old = join(&h, &room.code, "claude_code");
        let old_id = id_of(&h, &old);
        h.assign_role(old_id, Some("Coder")).unwrap();
        h.set_writer(&room.code, Some(old_id)).unwrap();
        let invite = h.replacement_invite(old_id).unwrap();
        let link = invite
            .split("room_url = ")
            .nth(1)
            .unwrap()
            .split(',')
            .next()
            .unwrap();
        let out = h
            .join(JoinArgs {
                room: link,
                app: "claude_code",
                label: None,
                model: None,
                folder: None,
                member_key: None,
            })
            .unwrap();
        assert!(out.contains("Bạn là Coder"), "{out}");
        assert!(h.member(&old).is_err());
        let members = h.members(&room.code).unwrap();
        assert_eq!(members.len(), 1);
        assert_eq!(members[0].role.as_deref(), Some("Coder"));
        let writer: Option<i64> = h
            .conn()
            .query_row("SELECT writer_member_id FROM rooms", [], |r| r.get(0))
            .unwrap();
        assert_eq!(writer, Some(members[0].id));
        // dùng lại link lần nữa thì chỉ là một thành viên mới chưa có vai
        h.join(JoinArgs {
            room: link,
            app: "claude_code",
            label: None,
            model: None,
            folder: None,
            member_key: None,
        })
        .unwrap();
        assert_eq!(h.members(&room.code).unwrap()[1].role, None);
    }

    #[test]
    fn remove_member_clears_writer() {
        let h = hub();
        let room = h.create_room("R", "", None, "review").unwrap();
        let k = join(&h, &room.code, "claude_code");
        let id = id_of(&h, &k);
        h.set_writer(&room.code, Some(id)).unwrap();
        h.remove_member(id).unwrap();
        assert!(h.members(&room.code).unwrap().is_empty());
        assert!(h.remove_member(id).is_err());
    }

    #[test]
    fn secretary_acts_only_on_user_requests() {
        let h = hub();
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        h.enable_secretary(tx);
        let room = h
            .create_room("", "thêm Apple Pay", Some("/tmp/shop"), "review")
            .unwrap();
        assert_eq!(room.name, "Thêm Apple Pay");
        let (_, sk) = h.secretary_job(room.id).unwrap().unwrap();
        let c = join(&h, &room.code, "claude_code");
        let cid = id_of(&h, &c);
        let t = join(&h, &room.code, "antigravity");
        let tid = id_of(&h, &t);
        h.assign_role(cid, Some("Coder")).unwrap();
        h.read(&c).unwrap();

        // agent không dùng được công cụ của thư ký
        assert!(h.pending_requests(&c).is_err());
        // không có yêu cầu thì thư ký không giao việc được
        assert!(h.assign_for_user(&sk, 999, "Coder", "làm gì đó").is_err());

        let rid = h
            .ask(
                &room.code,
                "giao Coder làm Apple Pay, cho Antigravity 1 làm Tester",
            )
            .unwrap();
        assert!(matches!(rx.try_recv(), Ok(SecretaryCall::Now(_))));
        assert!(h.secretary_has_work(room.id).unwrap());
        assert!(
            h.pending_requests(&sk)
                .unwrap()
                .contains(&format!("r{rid}"))
        );
        h.assign_for_user(&sk, rid, "Coder", "PLAN apple-pay")
            .unwrap();
        // yêu cầu của người dùng là sự đồng ý: giao luôn, Coder được đánh thức
        assert_eq!(h.handoffs(&room.code).unwrap()[0].status, "approved");
        assert!(h.has_wake(cid).unwrap());
        h.set_role_for_user(&sk, rid, tid, "Tester").unwrap();
        assert!(h.set_role_for_user(&sk, rid, tid, "Thư ký").is_err());
        h.answer_request(&sk, rid, "Đã đề xuất giao Coder, đã gán Tester.")
            .unwrap();
        assert!(h.pending_requests(&sk).unwrap().contains("Không có"));
        // không gọi tên ai: tin đi tới thư ký; có @vai: vào phòng
        assert_eq!(
            h.user_message(&room.code, "tiến độ sao rồi?").unwrap().0,
            "ask"
        );
        assert_eq!(
            h.user_message(&room.code, "@Coder dừng lại").unwrap().0,
            "post"
        );
        // thư ký không đếm là một agent cần đánh thức
        h.post_user(&room.code, "chào cả phòng").unwrap();
        assert!(!h.has_wake(h.member(&sk).unwrap().id).unwrap());
    }
}
