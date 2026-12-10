//! Lõi của Hub: phòng, thành viên, tin nhắn, định tuyến và gói bối cảnh.
//!
//! Mọi ghi vào database đi qua đây. Công cụ MCP và API quản lý chỉ gọi các
//! hàm công khai của [`Hub`].

use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{Arc, Mutex},
    time::Duration,
};

use anyhow::{Result, anyhow, bail};
use rand::Rng;
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use tokio::sync::Notify;

use crate::text;

/// Tin dài hơn mức này (ước lượng token) bị trả lại.
pub const MAX_MESSAGE_TOKENS: usize = 1500;
/// Câu trả lời cuối của lượt được Strix tự đăng, dài hơn mức này thì cắt. Phải nhỏ hơn
/// [`CONTEXT_BUDGET_TOKENS`], nếu không agent khác không bao giờ nhận được tin đó.
pub const MAX_REPLY_TOKENS: usize = 6000;
/// `roles.template_id` của vai Master: đầu mối nói chuyện với người dùng, mỗi phòng một người.
pub const MASTER_TEMPLATE: &str = "master";
/// Mở đầu dòng sự kiện giao việc đã duyệt.
const HANDOFF_EVENT_PREFIX: &str = "Giao việc cho @";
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
pub struct Hub {
    db: Mutex<Connection>,
    wakers: Mutex<HashMap<i64, Arc<Notify>>>,
    pub base_url: String,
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
    /// Việc đang làm của các lượt đang chạy (xem `activity.rs`), không ghi DB.
    pub(crate) activity: Mutex<HashMap<i64, crate::activity::TurnActivity>>,
    /// Thông tin đầu lượt của các lượt agent Strix mở đang chạy (`member_id` → `TurnStart`).
    pub(crate) active_turns: Mutex<HashMap<i64, TurnStart>>,
    /// Việc vừa được `hub_task_update` cập nhật trong lượt đang chạy (`member_id` → `task_id`).
    pub(crate) task_updated_in_turn: Mutex<HashMap<i64, i64>>,
    /// Giữ từ lúc ghi (hoặc nhận) file đính kèm tới khi có bản ghi trong DB, và trong lúc xoá:
    /// không xoá nhầm file đang được tải lên hay `hub_attach`. Lấy trước khoá DB.
    pub(crate) files: Mutex<()>,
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
    pub flow: String,
    pub is_master: bool,
    /// Cần nhận đủ gói bối cảnh ở lượt đọc tới (cột `summary_seen_version` = -1).
    needs_full: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct LabelView {
    pub id: i64,
    pub name: String,
    pub builtin: bool,
    pub writes_code: bool,
    pub instructions: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct MemberLabelView {
    pub id: i64,
    pub name: String,
    pub writes_code: bool,
}

#[derive(Debug, Clone, Deserialize)]
pub struct NewRoomProvider {
    pub provider: String,
    #[serde(default)]
    pub master: bool,
    #[serde(default)]
    pub label_ids: Vec<i64>,
    pub model: Option<String>,
    pub effort: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct RoomDefaultSource {
    pub name: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct RoomDefaultProvider {
    pub provider: String,
    pub enabled: bool,
    pub master: bool,
    pub label_ids: Vec<i64>,
    pub model: Option<String>,
    pub effort: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct RoomDefaults {
    pub from_room: Option<RoomDefaultSource>,
    pub providers: Vec<RoomDefaultProvider>,
}

#[derive(Debug, Clone, Serialize)]
pub struct RoomInfo {
    pub id: i64,
    pub code: String,
    pub name: String,
    pub goal: String,
    pub mode: String,
    pub flow: String,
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
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<crate::files::AttachmentView>,
    pub task_id: Option<i64>,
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
    /// Đang giữ vai Master.
    pub master: bool,
    /// Nhãn được gắn cho thành viên (trong phòng dùng nhãn).
    pub labels: Vec<MemberLabelView>,
    /// Việc đang làm trong lượt; chỉ có khi agent Strix mở đang `working`.
    pub activity: Option<crate::activity::Activity>,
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
            canvas: Mutex::new(HashMap::new()),
            git_kicked: Mutex::new(Default::default()),
            git_kick: Notify::new(),
            agent_runs: Mutex::new(HashMap::new()),
            wake_now: Mutex::new(Default::default()),
            resumed_at: Mutex::new(HashMap::new()),
            prompt_waiters: Mutex::new(HashMap::new()),
            answered_in_turn: Mutex::new(Default::default()),
            memory: Mutex::new(crate::memguard::MemoryGuard::off()),
            activity: Mutex::new(HashMap::new()),
            active_turns: Mutex::new(HashMap::new()),
            task_updated_in_turn: Mutex::new(HashMap::new()),
            files: Mutex::new(()),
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
        drop(conn);
        self.room_info(&code)
    }

    pub fn room_info(&self, code: &str) -> Result<RoomInfo> {
        let conn = self.conn();
        let (id, name, goal, mode, flow, project, folder, project_id, pinned) = conn
            .query_row(
                "SELECT r.id, r.name, r.goal, r.mode, r.flow, p.name, p.folder, r.project_id, r.pinned FROM rooms r LEFT JOIN projects p ON p.id = r.project_id WHERE r.code = ?1",
                [code],
                |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?, r.get::<_, String>(3)?, r.get::<_, String>(4)?, r.get::<_, Option<String>>(5)?, r.get::<_, Option<String>>(6)?, r.get::<_, Option<i64>>(7)?, r.get::<_, bool>(8)?)),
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
            flow,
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

    pub fn list_labels(&self) -> Result<Vec<LabelView>> {
        let conn = self.conn();
        let mut stmt = conn.prepare(
            "SELECT id, name, builtin, writes_code, instructions FROM labels ORDER BY builtin DESC, id ASC",
        )?;
        let rows = stmt
            .query_map([], |r| {
                Ok(LabelView {
                    id: r.get(0)?,
                    name: r.get(1)?,
                    builtin: r.get::<_, i64>(2)? != 0,
                    writes_code: r.get::<_, i64>(3)? != 0,
                    instructions: r.get(4)?,
                })
            })?
            .collect::<Result<_, _>>()?;
        Ok(rows)
    }

    pub fn create_label(&self, name: &str) -> Result<LabelView> {
        let trimmed = name.trim();
        if trimmed.is_empty() || trimmed.chars().count() > 30 || trimmed.contains(['\n', '\r']) {
            bail!("tên nhãn cần 1 đến 30 ký tự, không xuống dòng");
        }
        let conn = self.conn();
        let mut stmt = conn.prepare(
            "SELECT id, name, builtin, writes_code, instructions FROM labels ORDER BY builtin DESC, id ASC",
        )?;
        let existing: Vec<LabelView> = stmt
            .query_map([], |r| {
                Ok(LabelView {
                    id: r.get(0)?,
                    name: r.get(1)?,
                    builtin: r.get::<_, i64>(2)? != 0,
                    writes_code: r.get::<_, i64>(3)? != 0,
                    instructions: r.get(4)?,
                })
            })?
            .collect::<Result<_, _>>()?;
        if let Some(found) = existing.into_iter().find(|l| text::same_name(trimmed, &l.name)) {
            return Ok(found);
        }
        conn.execute(
            "INSERT INTO labels(name, builtin, writes_code, instructions) VALUES (?1, 0, 0, '')",
            [trimmed],
        )?;
        let id = conn.last_insert_rowid();
        Ok(LabelView {
            id,
            name: trimmed.to_string(),
            builtin: false,
            writes_code: false,
            instructions: String::new(),
        })
    }

    pub fn room_defaults(&self) -> Result<RoomDefaults> {
        let conn = self.conn();
        let latest: Option<(i64, String, Option<i64>)> = conn
            .query_row(
                "SELECT id, name, master_member_id FROM rooms WHERE flow = 'labels' ORDER BY id DESC LIMIT 1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        if let Some((rid, name, master_member_id)) = latest {
            let mut label_stmt = conn.prepare(
                "SELECT ml.label_id FROM member_labels ml JOIN labels l ON l.id = ml.label_id
                 WHERE ml.member_id = ?1 ORDER BY l.builtin DESC, l.id ASC",
            )?;
            let mut providers = Vec::with_capacity(3);
            for (provider_name, app) in [("claude", "claude_code"), ("antigravity", "antigravity"), ("codex", "codex")] {
                let member: Option<(i64, Option<String>, Option<String>)> = conn
                    .query_row(
                        "SELECT id, model, effort FROM members
                         WHERE room_id = ?1 AND app = ?2 AND status != 'removed' ORDER BY id LIMIT 1",
                        params![rid, app],
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                    )
                    .optional()?;
                let item = match member {
                    Some((mid, model, effort)) => {
                        let label_ids: Vec<i64> = label_stmt
                            .query_map([mid], |r| r.get(0))?
                            .collect::<Result<_, _>>()?;
                        RoomDefaultProvider {
                            provider: provider_name.to_string(),
                            enabled: true,
                            master: master_member_id == Some(mid),
                            label_ids,
                            model,
                            effort,
                        }
                    }
                    None => RoomDefaultProvider {
                        provider: provider_name.to_string(),
                        enabled: false,
                        master: false,
                        label_ids: vec![],
                        model: None,
                        effort: None,
                    },
                };
                providers.push(item);
            }
            return Ok(RoomDefaults {
                from_room: Some(RoomDefaultSource { name }),
                providers,
            });
        }

        let label_ids_for = |names: &[&str]| -> Result<Vec<i64>> {
            let mut ids = Vec::new();
            for name in names {
                if let Some(id) = conn
                    .query_row("SELECT id FROM labels WHERE name = ?1", [name], |r| r.get(0))
                    .optional()?
                {
                    ids.push(id);
                }
            }
            Ok(ids)
        };
        Ok(RoomDefaults {
            from_room: None,
            providers: vec![
                RoomDefaultProvider {
                    provider: "claude".to_string(),
                    enabled: true,
                    master: true,
                    label_ids: label_ids_for(&["Planning", "Code"])?,
                    model: None,
                    effort: None,
                },
                RoomDefaultProvider {
                    provider: "antigravity".to_string(),
                    enabled: true,
                    master: false,
                    label_ids: label_ids_for(&["Design", "Design review"])?,
                    model: None,
                    effort: None,
                },
                RoomDefaultProvider {
                    provider: "codex".to_string(),
                    enabled: false,
                    master: false,
                    label_ids: label_ids_for(&["Code"])?,
                    model: None,
                    effort: None,
                },
            ],
        })
    }

    pub fn create_labels_room(&self, folder: &str, providers: &[NewRoomProvider]) -> Result<RoomInfo> {
        let folder = folder.trim();
        if folder.is_empty() {
            bail!("cần chọn thư mục dự án");
        }
        if providers.is_empty() || providers.len() > 3 {
            bail!("cần chọn từ 1 đến 3 provider");
        }
        struct ParsedProvider {
            provider: crate::agents::Provider,
            master: bool,
            label_ids: Vec<i64>,
            model: Option<String>,
            effort: Option<String>,
        }
        let mut parsed = Vec::with_capacity(providers.len());
        let mut master_count = 0usize;
        for item in providers {
            let provider = crate::agents::Provider::parse(&item.provider)?;
            if parsed.iter().any(|p: &ParsedProvider| p.provider == provider) {
                bail!("mỗi provider chỉ được chọn một lần trong phòng");
            }
            if item.master {
                master_count += 1;
            }
            let (model, effort) = crate::agents::normalize_provider_opts(
                provider,
                item.model.as_deref(),
                item.effort.as_deref(),
            )?;
            let mut label_ids = Vec::with_capacity(item.label_ids.len());
            for &lid in &item.label_ids {
                if !label_ids.contains(&lid) {
                    label_ids.push(lid);
                }
            }
            parsed.push(ParsedProvider {
                provider,
                master: item.master,
                label_ids,
                model,
                effort,
            });
        }
        if master_count > 1 {
            bail!("mỗi phòng chỉ có một Master");
        }
        if master_count == 0 {
            parsed[0].master = true;
        }

        let code = {
            let conn = self.conn();
            let tx = conn.unchecked_transaction()?;
            let project_id = upsert_project(&tx, folder)?;
            let code = loop {
                let c = random_code(4);
                let taken: bool = tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM rooms WHERE code=?1)",
                    [&c],
                    |r| r.get(0),
                )?;
                if !taken {
                    break c;
                }
            };
            tx.execute(
                "INSERT INTO rooms(code, project_id, name, goal, mode, flow, last_opened_at)
                 VALUES (?1, ?2, 'New room', '', 'review', 'labels', unixepoch())",
                params![code, project_id],
            )?;
            let rid = tx.last_insert_rowid();

            let mut label_names: HashMap<i64, String> = HashMap::new();
            for item in &parsed {
                for &lid in &item.label_ids {
                    if !label_names.contains_key(&lid) {
                        let name: String = tx
                            .query_row("SELECT name FROM labels WHERE id = ?1", [lid], |r| r.get(0))
                            .optional()?
                            .ok_or_else(|| anyhow!("không có nhãn #{lid}"))?;
                        label_names.insert(lid, name);
                    }
                }
            }

            let mut master_member_id: Option<i64> = None;
            for item in &parsed {
                let app = item.provider.app();
                let label = provider_display(app);
                let key = format!("mk_{}", random_code(10));
                let session = crate::agents::initial_cli_session(item.provider);
                tx.execute(
                    "INSERT INTO members(room_id, app, label, model, effort, folder, session_key, role_id, launched_by_hub, wake_mode, status, last_seen_at, summary_seen_version, cli_session_id)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, NULL, 1, 'resume', 'waiting', unixepoch(), -1, ?8)",
                    params![rid, app, label, item.model, item.effort, folder, key, session],
                )?;
                let mid = tx.last_insert_rowid();
                for &lid in &item.label_ids {
                    tx.execute(
                        "INSERT INTO member_labels(member_id, label_id) VALUES (?1, ?2)",
                        params![mid, lid],
                    )?;
                }
                if item.master {
                    master_member_id = Some(mid);
                }
                let names: Vec<&str> = item
                    .label_ids
                    .iter()
                    .filter_map(|id| label_names.get(id).map(String::as_str))
                    .collect();
                let mut parts = Vec::new();
                if !names.is_empty() {
                    parts.push(names.join(", "));
                }
                if item.master {
                    parts.push("Master".to_string());
                }
                let event = if parts.is_empty() {
                    format!("Strix đã mở {label}.")
                } else {
                    format!("Strix đã mở {label} ({}).", parts.join("; "))
                };
                insert_event(&tx, rid, &event)?;
            }
            tx.execute(
                "UPDATE rooms SET master_member_id = ?1 WHERE id = ?2",
                params![master_member_id, rid],
            )?;
            tx.commit()?;
            code
        };
        self.room_info(&code)
    }

    pub fn set_master(&self, code: &str, member_id: i64) -> Result<()> {
        let conn = self.conn();
        let (rid, flow): (i64, String) = conn
            .query_row(
                "SELECT id, flow FROM rooms WHERE code = ?1",
                [code],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?
            .ok_or_else(|| anyhow!("không có phòng {code}"))?;
        if flow != "labels" {
            bail!("phòng này dùng vai, hãy gán vai Master thay vì đổi Master theo nhãn");
        }
        let m = member_by_id(&conn, member_id)?;
        if m.room_id != rid || m.status == "removed" {
            bail!("thành viên không ở phòng này");
        }
        if m.observer {
            bail!("thành viên chỉ quan sát không làm Master được");
        }
        let tx = conn.unchecked_transaction()?;
        tx.execute(
            "UPDATE rooms SET master_member_id = ?1 WHERE id = ?2",
            params![member_id, rid],
        )?;
        tx.execute(
            "UPDATE members SET summary_seen_version = -1 WHERE room_id = ?1 AND status != 'removed'",
            [rid],
        )?;
        insert_event(&tx, rid, &format!("{} làm Master.", m.label))?;
        tx.commit()?;
        Ok(())
    }

    pub fn update_member_labels(
        &self,
        member_id: i64,
        label_ids: &[i64],
        model: Option<Option<&str>>,
        effort: Option<Option<&str>>,
    ) -> Result<()> {
        let conn = self.conn();
        let m = member_by_id(&conn, member_id)?;
        if m.status == "removed" {
            bail!("{} đã rời phòng", m.label);
        }
        if m.flow != "labels" {
            bail!("phòng này dùng vai, không dùng nhãn");
        }
        let provider = crate::agents::Provider::parse(&m.app)?;
        let (cur_model, cur_effort): (Option<String>, Option<String>) = conn.query_row(
            "SELECT model, effort FROM members WHERE id = ?1",
            [member_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        let (new_model, new_effort) = if model.is_some() || effort.is_some() {
            let req_model = match model {
                Some(inner) => inner,
                None => cur_model.as_deref(),
            };
            let req_effort = match effort {
                Some(inner) => inner,
                None => cur_effort.as_deref(),
            };
            let (norm_model, norm_effort) =
                crate::agents::normalize_provider_opts(provider, req_model, req_effort)?;
            (
                if model.is_some() { norm_model } else { cur_model },
                if effort.is_some() { norm_effort } else { cur_effort },
            )
        } else {
            (cur_model, cur_effort)
        };

        let mut unique_ids = Vec::with_capacity(label_ids.len());
        for &lid in label_ids {
            if !unique_ids.contains(&lid) {
                unique_ids.push(lid);
            }
        }
        let mut names = Vec::with_capacity(unique_ids.len());
        for &lid in &unique_ids {
            let name: String = conn
                .query_row("SELECT name FROM labels WHERE id = ?1", [lid], |r| r.get(0))
                .optional()?
                .ok_or_else(|| anyhow!("không có nhãn #{lid}"))?;
            names.push(name);
        }

        let tx = conn.unchecked_transaction()?;
        tx.execute("DELETE FROM member_labels WHERE member_id = ?1", [member_id])?;
        for &lid in &unique_ids {
            tx.execute(
                "INSERT INTO member_labels(member_id, label_id) VALUES (?1, ?2)",
                params![member_id, lid],
            )?;
        }
        if model.is_some() || effort.is_some() {
            tx.execute(
                "UPDATE members SET model = ?2, effort = ?3 WHERE id = ?1",
                params![member_id, new_model, new_effort],
            )?;
        }
        tx.execute(
            "UPDATE members SET summary_seen_version = -1 WHERE room_id = ?1 AND status != 'removed'",
            [m.room_id],
        )?;
        let event = if names.is_empty() {
            format!("{}: không có nhãn", m.label)
        } else {
            format!("{}: {}", m.label, names.join(", "))
        };
        insert_event(&tx, m.room_id, &event)?;
        let woken = crate::tasks::on_member_labels_changed(&tx, m.room_id, member_id, &unique_ids)?;
        tx.commit()?;
        drop(conn);
        self.wake(&woken);
        Ok(())
    }

    pub fn members(&self, code: &str) -> Result<Vec<MemberView>> {
        let mut rows = {
            let conn = self.conn();
            let mut stmt = conn.prepare(
                "SELECT m.id, m.label, m.app, ro.name, m.status, m.observer, m.launched_by_hub, m.model, m.effort, m.wake_error,
                        r.flow, r.master_member_id, r.writer_member_id, m.slept_at IS NOT NULL, ro.template_id
                 FROM members m JOIN rooms r ON r.id = m.room_id
                 LEFT JOIN roles ro ON ro.id = m.role_id WHERE r.code = ?1 AND m.status != 'removed' ORDER BY m.id",
            )?;
            let raw: Vec<(MemberView, String, Option<i64>, Option<i64>, Option<String>)> = stmt
                .query_map([code], |r| {
                    Ok((
                        MemberView {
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
                            writer: false,
                            asleep: r.get(13)?,
                            master: false,
                            labels: Vec::new(),
                            activity: None,
                        },
                        r.get::<_, String>(10)?,
                        r.get::<_, Option<i64>>(11)?,
                        r.get::<_, Option<i64>>(12)?,
                        r.get::<_, Option<String>>(14)?,
                    ))
                })?
                .collect::<Result<_, _>>()?;
            let mut label_stmt = conn.prepare(
                "SELECT l.id, l.name, l.writes_code
                 FROM member_labels ml JOIN labels l ON l.id = ml.label_id
                 WHERE ml.member_id = ?1 ORDER BY l.builtin DESC, l.id ASC",
            )?;
            let mut out = Vec::with_capacity(raw.len());
            for (mut view, flow, master_member_id, writer_member_id, template_id) in raw {
                let labels: Vec<MemberLabelView> = label_stmt
                    .query_map([view.id], |r| {
                        Ok(MemberLabelView {
                            id: r.get(0)?,
                            name: r.get(1)?,
                            writes_code: r.get::<_, i64>(2)? != 0,
                        })
                    })?
                    .collect::<Result<_, _>>()?;
                view.master = if flow == "labels" {
                    master_member_id == Some(view.id)
                } else {
                    template_id.as_deref() == Some(MASTER_TEMPLATE)
                };
                view.writer = if flow == "labels" {
                    labels.iter().any(|l| l.writes_code)
                } else {
                    writer_member_id == Some(view.id)
                };
                view.labels = labels;
                out.push(view);
            }
            out
        };
        // Theo lượt còn chạy, không theo `status`: agent có thể tự báo done/waiting giữa lượt.
        for m in rows.iter_mut() {
            m.activity = self.activity_view(m.id);
        }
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
        let (rid, flow): (i64, String) = conn
            .query_row(
                "SELECT id, flow FROM rooms WHERE code = ?1",
                [&code],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?
            .ok_or_else(|| anyhow!("không có phòng {code}"))?;
        if let Some(key) = a.member_key
            && let Some(m) = find_member(&conn, key)?
        {
            if m.room_id != rid {
                bail!("member_key này thuộc phòng khác");
            }
            conn.execute(
                "UPDATE members SET status = CASE WHEN (SELECT flow FROM rooms WHERE id = members.room_id) = 'roles' AND role_id IS NULL AND observer = 0 THEN 'waiting_role' ELSE 'waiting' END,
                 last_seen_at = unixepoch(), summary_seen_version = -1, idle_since = NULL, slept_at = NULL WHERE id = ?1",
                [m.id],
            )?;
            let m = find_member(&conn, key)?.expect("vừa đọc");
            return briefing(&conn, &m);
        }
        let app = a.app.trim();
        if !matches!(app, "claude_code" | "antigravity" | "codex") {
            bail!("app phải là claude_code, antigravity hoặc codex");
        }
        let label = if flow == "labels" {
            let label = provider_display(app).to_string();
            let replace_target: Option<i64> = if let Some(ref token) = replace {
                let key = format!("replace:{token}");
                let old_id: Option<i64> = conn
                    .query_row("SELECT value FROM settings WHERE key = ?1", [&key], |r| {
                        r.get::<_, String>(0)
                    })
                    .optional()?
                    .and_then(|v| v.parse::<i64>().ok());
                match old_id {
                    Some(oid) => {
                        let old = member_by_id(&conn, oid)?;
                        if old.room_id == rid && old.status != "removed" {
                            Some(old.id)
                        } else {
                            None
                        }
                    }
                    None => None,
                }
            } else {
                None
            };
            let dup: bool = conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM members WHERE room_id = ?1 AND app = ?2 AND status != 'removed' AND id IS NOT ?3)",
                params![rid, app, replace_target],
                |r| r.get(0),
            )?;
            if dup {
                bail!("Phòng đã có {label}; hãy dùng lời mời Replace (thay phiên) hoặc cho {label} rời phòng trước.");
            }
            label
        } else {
            match a.label.map(str::trim).filter(|s| !s.is_empty()) {
                Some(l) => l.to_string(),
                None => {
                    let n: i64 = conn.query_row(
                        "SELECT count(*) FROM members WHERE room_id=?1 AND app=?2",
                        params![rid, app],
                        |r| r.get(0),
                    )?;
                    format!("{} {}", app_display(app), n + 1)
                }
            }
        };
        let initial_status = if flow == "labels" {
            "waiting"
        } else {
            "waiting_role"
        };
        let key = format!("mk_{}", random_code(10));
        conn.execute(
            "INSERT INTO members(room_id, app, label, model, folder, session_key, wake_mode, status, last_seen_at, summary_seen_version)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'listen', ?7, unixepoch(), -1)",
            params![rid, app, label, a.model, a.folder, key, initial_status],
        )?;
        let mid = conn.last_insert_rowid();
        let replaced = match replace {
            Some(t) => take_replacement(&conn, rid, &t, mid)?,
            None => false,
        };
        if !replaced {
            let msg = if flow == "labels" {
                format!("{label} vừa vào phòng, chưa có nhãn.")
            } else {
                format!("{label} vừa vào phòng, chưa có vai.")
            };
            insert_event(&conn, rid, &msg)?;
        }
        let m = member_by_id(&conn, mid)?;
        briefing(&conn, &m)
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
                "UPDATE members SET status = CASE WHEN (SELECT flow FROM rooms WHERE id = members.room_id) = 'roles' AND role_id IS NULL AND observer = 0 THEN 'waiting_role' ELSE 'waiting' END WHERE id = ?1",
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
        if m.flow == "labels" {
            bail!("phòng này phân công theo nhãn, không dùng vai; hãy chỉnh nhãn của thành viên");
        }
        match role {
            None => {
                conn.execute("UPDATE members SET role_id=NULL, observer=1, status='waiting', summary_seen_version=-1 WHERE id=?1", [member_id])?;
                // Người chỉ quan sát không ghi file: bỏ chọn người ghi nếu là họ.
                clear_writer(&conn, m.room_id, member_id)?;
                insert_event(&conn, m.room_id, &format!("{} chỉ quan sát.", m.label))?;
            }
            Some(name) => {
                let role_id: i64 = conn
                    .query_row(
                        "SELECT id FROM roles WHERE lower(name)=lower(?1)",
                        [name],
                        |r| r.get(0),
                    )
                    .optional()?
                    .ok_or_else(|| anyhow!("không có vai {name}"))?;
                check_single_master(&conn, m.room_id, role_id, Some(member_id))?;
                conn.execute(
                    "UPDATE members SET role_id=?2, observer=0, status='waiting', summary_seen_version=-1 WHERE id=?1",
                    params![member_id, role_id],
                )?;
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
        let (rid, flow): (i64, String) = conn
            .query_row(
                "SELECT id, flow FROM rooms WHERE code = ?1",
                [code],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?
            .ok_or_else(|| anyhow!("không có phòng {code}"))?;
        if flow == "labels" {
            bail!("phòng này phân công theo nhãn, quyền sửa code đi theo nhãn Code");
        }
        let text = match member_id {
            Some(id) => {
                let m = member_by_id(&conn, id)?;
                if m.room_id != rid || m.status == "removed" {
                    bail!("thành viên không ở phòng này");
                }
                if m.observer {
                    bail!("thành viên chỉ quan sát không làm người ghi file được");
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
        let (id, woken) = {
            let conn = self.conn();
            let rid = room_id(&conn, code)?;
            post_inner(&conn, rid, None, "chat", body, None)?
        };
        self.wake(&woken);
        Ok(id)
    }

    pub fn post_user_with_attachments(
        &self,
        code: &str,
        body: &str,
        attachment_ids: &[i64],
    ) -> Result<i64> {
        if attachment_ids.is_empty() {
            if body.trim().is_empty() {
                bail!("tin nhắn trống");
            }
            return self.post_user(code, body);
        }
        let mut unique_ids = Vec::with_capacity(attachment_ids.len());
        for &id in attachment_ids {
            if !unique_ids.contains(&id) {
                unique_ids.push(id);
            }
        }
        let (id, woken) = {
            let conn = self.conn();
            let rid = room_id(&conn, code)?;
            for &aid in &unique_ids {
                let valid: bool = conn
                    .query_row(
                        "SELECT EXISTS(SELECT 1 FROM attachments WHERE id = ?1 AND room_id = ?2 AND member_id IS NULL AND message_id IS NULL)",
                        params![aid, rid],
                        |r| r.get(0),
                    )?;
                if !valid {
                    bail!("file đính kèm #{aid} không hợp lệ hoặc đã được gửi");
                }
            }
            let (msg_id, woken) = post_inner(&conn, rid, None, "chat", body, None)?;
            for &aid in &unique_ids {
                conn.execute(
                    "UPDATE attachments SET message_id = ?1 WHERE id = ?2 AND room_id = ?3",
                    params![msg_id, aid, rid],
                )?;
            }
            (msg_id, woken)
        };
        self.wake(&woken);
        Ok(id)
    }

    pub fn post_agent(&self, key: &str, body: &str, reply_to: Option<i64>) -> Result<String> {
        let m = self.member(key)?;
        if m.observer {
            bail!("thành viên chỉ quan sát không gửi tin vào phòng");
        }
        if m.role_name.is_none() {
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
            self.post_member_message(&conn, &m, body, reply_to)?
        };
        self.wake(&woken);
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
        briefing(&conn, &m)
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
    /// [`REPLY_WAIT_SECS`]), hay đang có tin đánh thức. Người chỉ quan sát không ngủ.
    fn sleep_if_idle(&self, m: &Member) -> Result<Option<String>> {
        let conn = self.conn();
        let n = conn.execute(
            "UPDATE members SET status = 'waiting', slept_at = unixepoch(), idle_since = NULL
             WHERE id = ?1 AND launched_by_hub = 0 AND status != 'removed'
               AND (members.role_id IS NOT NULL OR EXISTS(SELECT 1 FROM rooms r WHERE r.id = members.room_id AND r.flow = 'labels'))
               AND observer = 0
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
                              AND (h.from_member_id = ?1 OR h.to_role_id = members.role_id))
               AND NOT EXISTS(SELECT 1 FROM tasks t WHERE t.member_id = members.id
                              AND t.status IN ('todo','queued','running','failed'))",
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
        if m.flow == "labels" {
            bail!("phòng này phân công theo nhãn, không dùng hub_handoff; hãy gọi @Claude, @Antigravity hoặc @Codex");
        }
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
            let body = format!("đề xuất giao việc cho @{to_role}: {brief}");
            let (msg_id, _) = post_inner_silent(&conn, m.room_id, Some(&m), "handoff", &body)?;
            conn.execute(
                "INSERT INTO handoffs(room_id, message_id, from_member_id, to_role_id, brief) VALUES (?1, ?2, ?3, ?4, ?5)",
                params![m.room_id, msg_id, m.id, to_role_id, brief],
            )?;
            let hid = conn.last_insert_rowid();
            let mode: String =
                conn.query_row("SELECT mode FROM rooms WHERE id=?1", [m.room_id], |r| {
                    r.get(0)
                })?;
            if mode == "auto" {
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
        let mut hits: Vec<(i64, String, String, String)> = vec![];
        let mut stmt = conn.prepare(
            "SELECT m.id, COALESCE(m.role_name, CASE WHEN m.member_id IS NULL THEN 'Bạn' ELSE 'agent' END), snippet(messages_fts, 0, '[', ']', '…', 16), m.body
             FROM messages_fts JOIN messages m ON m.id = messages_fts.rowid
             WHERE messages_fts MATCH ?1 AND m.room_id = ?2 ORDER BY rank LIMIT ?3",
        )?;
        let rows = stmt.query_map(params![q, m.room_id, limit], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
            ))
        })?;
        for row in rows {
            hits.push(row?);
        }

        let folders = work_folders(&conn, m.id)?;
        let mut files: HashMap<i64, Vec<String>> = HashMap::new();
        // Mới nhất trước, để tin khớp theo tên file lấy bản gần đây khi vượt `limit`.
        let mut by_name: Vec<i64> = vec![];
        let words: Vec<String> = query
            .split(|c: char| !c.is_alphanumeric())
            .filter(|w| !w.is_empty())
            .map(str::to_lowercase)
            .collect();
        let mut stmt = conn.prepare(
            "SELECT message_id, path FROM attachments WHERE room_id = ?1 AND message_id IS NOT NULL
             ORDER BY message_id DESC, id",
        )?;
        let rows = stmt.query_map([m.room_id], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
        })?;
        for row in rows {
            let (id, path) = row?;
            let lower = path.to_lowercase();
            if words.iter().all(|w| lower.contains(w.as_str())) && by_name.last() != Some(&id) {
                by_name.push(id);
            }
            files.entry(id).or_default().push(path);
        }
        // Tin chỉ có file không có chữ cho FTS: tìm thêm theo tên file.
        for id in by_name {
            if hits.len() as i64 >= limit {
                break;
            }
            if hits.iter().any(|h| h.0 == id) {
                continue;
            }
            hits.push(conn.query_row(
                "SELECT id, COALESCE(role_name, CASE WHEN member_id IS NULL THEN 'Bạn' ELSE 'agent' END), substr(body, 1, 80), body
                 FROM messages WHERE id = ?1",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )?);
        }

        let mut out = String::new();
        for (id, who, snip, body) in hits {
            let paths: Vec<String> = files
                .get(&id)
                .into_iter()
                .flatten()
                .map(|p| local_path(&folders, p))
                .filter(|p| !body.contains(p.as_str()))
                .collect();
            let list = match (paths.is_empty(), snip.is_empty()) {
                (true, _) => String::new(),
                (false, true) => format!("[Đính kèm: {}]", paths.join(", ")),
                (false, false) => format!(" [Đính kèm: {}]", paths.join(", ")),
            };
            out.push_str(&format!("#{id} {who}: {snip}{list}\n"));
        }
        Ok(if out.is_empty() {
            "không tìm thấy.".into()
        } else {
            out
        })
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
        "codex" => "Codex",
        "claude_code" => "Claude Code",
        "gemini_cli" => "Gemini",
        "antigravity" => "Antigravity",
        other => other,
    }
}

pub(crate) fn provider_display(app: &str) -> &str {
    match app {
        "codex" => "Codex",
        "claude_code" => "Claude",
        "antigravity" | "gemini_cli" => "Antigravity",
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

const MEMBER_SELECT: &str = "SELECT m.id, m.room_id, m.label, m.app, m.role_id,
    CASE WHEN r.flow = 'labels' THEN m.label ELSE ro.name END,
    m.observer, m.read_upto_msg_id, m.session_key,
    m.summary_seen_version < 0, m.status, r.flow,
    CASE WHEN r.flow = 'labels' THEN (r.master_member_id IS m.id) ELSE (ro.template_id IS 'master') END
    FROM members m JOIN rooms r ON r.id = m.room_id LEFT JOIN roles ro ON ro.id = m.role_id";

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
        needs_full: r.get(9)?,
        status: r.get(10)?,
        flow: r.get(11)?,
        is_master: r.get(12)?,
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

pub(crate) struct RoomMember {
    pub(crate) id: i64,
    pub(crate) role: Option<String>,
    pub(crate) observer: bool,
    pub(crate) master: bool,
}

/// Chặn người thứ hai nhận vai Master trong phòng. `member_id`: người đang được gán vai (giữ
/// lại vai của chính mình thì được). Thay phiên không đi qua đây vì vai được chuyển, không nhân đôi.
pub(crate) fn check_single_master(
    conn: &Connection,
    room_id: i64,
    role_id: i64,
    member_id: Option<i64>,
) -> Result<()> {
    let flow: Option<String> = conn
        .query_row("SELECT flow FROM rooms WHERE id = ?1", [room_id], |r| r.get(0))
        .optional()?;
    if flow.as_deref() == Some("labels") {
        return Ok(());
    }
    let holder: Option<String> = conn
        .query_row(
            "SELECT m.label FROM members m JOIN roles ro ON ro.id = m.role_id
             WHERE m.room_id = ?1 AND ro.template_id = ?4 AND m.status != 'removed' AND m.id IS NOT ?3
               AND EXISTS(SELECT 1 FROM roles WHERE id = ?2 AND template_id = ?4)
             ORDER BY m.id LIMIT 1",
            params![room_id, role_id, member_id, MASTER_TEMPLATE],
            |r| r.get(0),
        )
        .optional()?;
    if let Some(label) = holder {
        bail!(
            "phòng đã có Master là {label}, mỗi phòng chỉ một Master. Cho {label} đổi vai hoặc rời phòng trước; nếu nó mất kết nối thì dùng Resume, Restart hoặc Replace trên chính nó."
        );
    }
    Ok(())
}

pub(crate) fn room_members(conn: &Connection, room_id: i64) -> Result<Vec<RoomMember>> {
    let mut stmt = conn.prepare(
        "SELECT m.id,
                CASE WHEN r.flow = 'labels' THEN m.label ELSE ro.name END,
                m.observer,
                CASE WHEN r.flow = 'labels' THEN (r.master_member_id IS m.id) ELSE (ro.template_id IS ?2) END
         FROM members m JOIN rooms r ON r.id = m.room_id
         LEFT JOIN roles ro ON ro.id = m.role_id
         WHERE m.room_id = ?1 AND m.status != 'removed'
         ORDER BY m.id",
    )?;
    let rows = stmt
        .query_map(params![room_id, MASTER_TEMPLATE], |r| {
            Ok(RoomMember {
                id: r.get(0)?,
                role: r.get(1)?,
                observer: r.get::<_, i64>(2)? != 0,
                master: r.get(3)?,
            })
        })?
        .collect::<Result<_, _>>()?;
    Ok(rows)
}

/// Ghi tin và định tuyến. Trả về id tin và danh sách thành viên cần đánh thức.
///
/// - Tin của người dùng không gọi tên ai: đánh thức Master; phòng chưa có Master thì đánh thức
///   mọi thành viên có vai.
/// - Có `@vai`: chỉ đánh thức người giữ vai đó.
/// - Tin của agent: chỉ đánh thức người được gọi tên hoặc tác giả tin được trả lời.
/// - Người khác vẫn có dòng inbox (wake = 0) và đọc tin ở lượt sau.
///
/// Câu trả lời cuối Strix tự đăng có luật riêng: xem [`Hub::post_turn_reply`].
pub(crate) fn post_inner(
    conn: &Connection,
    room_id: i64,
    sender: Option<&Member>,
    kind: &str,
    body: &str,
    reply_to: Option<i64>,
) -> Result<(i64, Vec<i64>)> {
    let (flow, room_name): (String, String) = conn.query_row(
        "SELECT flow, name FROM rooms WHERE id = ?1",
        [room_id],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    if sender.is_none() && kind == "chat" && flow == "labels" && room_name == "New room" {
        let title = text::title_from_goal(body);
        if !title.is_empty() {
            conn.execute(
                "UPDATE rooms SET name = ?1 WHERE id = ?2",
                params![title, room_id],
            )?;
        }
    }
    let mentions = text::mentions(body);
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
    let msg_id = insert_message(conn, room_id, sender, kind, body, reply_to, &flow, None)?;
    let members = room_members(conn, room_id)?;
    let has_master = members.iter().any(|m| m.master && !m.observer);
    let fallback_to_master = sender.is_none()
        && (mentions.is_empty()
            || (flow == "labels"
                && !members
                    .iter()
                    .any(|rm| !rm.observer && rm.role.is_some() && mentioned(&mentions, rm))));
    let woken = deliver(conn, room_id, sender.map(|m| m.id), msg_id, |rm| match sender {
        None if fallback_to_master => !has_master || rm.master,
        None => mentioned(&mentions, rm),
        Some(_) => mentioned(&mentions, rm) || reply_author == Some(rm.id),
    })?;
    conn.execute(
        "UPDATE rooms SET last_opened_at = unixepoch() WHERE id=?1 AND ?2",
        params![room_id, sender.is_none()],
    )?;
    Ok((msg_id, woken))
}

pub(crate) fn mentioned(mentions: &[String], rm: &RoomMember) -> bool {
    rm.role
        .as_deref()
        .is_some_and(|r| mentions.iter().any(|m| text::same_name(m, r)))
}

/// Kiểm tra tin có mở đầu bằng từ khoá trạng thái (`ASK`, `BLOCKED`...) theo sau bởi
/// khoảng trắng, `:`, dấu gạch ngang hoặc hết chuỗi (chấp nhận bọc `**...**`).
pub(crate) fn starts_with_keyword(body: &str, kw: &str) -> bool {
    let s = body.trim_start();
    let rest = if let Some(inner) = s.strip_prefix("**") {
        let Some(after_kw) = inner.strip_prefix(kw) else {
            return false;
        };
        let Some(after_bold) = after_kw.strip_prefix("**") else {
            return false;
        };
        after_bold
    } else {
        let Some(after_kw) = s.strip_prefix(kw) else {
            return false;
        };
        after_kw
    };
    rest.is_empty()
        || rest.starts_with(|c: char| c.is_whitespace() || matches!(c, ':' | '-' | '—' | '–'))
}

pub(crate) fn open_task_for_member(conn: &Connection, member_id: i64) -> Result<Option<i64>> {
    Ok(conn
        .query_row(
            "SELECT id FROM tasks WHERE member_id = ?1 AND status IN ('queued','running','failed')
             ORDER BY id LIMIT 1",
            [member_id],
            |r| r.get(0),
        )
        .optional()?)
}

#[derive(Debug, Clone)]
struct TurnContext {
    plan_mark: Option<i64>,
    woken_by_user: bool,
    is_plan_report_only: bool,
    inherited_task_id: Option<i64>,
    ask_asker_member_id: Option<i64>,
}

struct TurnRouting {
    task_id: Option<i64>,
    active_task: Option<i64>,
    inherited_task_id: Option<i64>,
    ask_asker_member_id: Option<i64>,
    plans_to_link: Vec<i64>,
}

struct WakeMsgRow {
    id: i64,
    sender_id: Option<i64>,
    kind: String,
    body: String,
    task_id: Option<i64>,
}

fn summarize_wakes(
    conn: &Connection,
    member_id: i64,
    wake_rows: &[WakeMsgRow],
) -> Result<(bool, bool, Option<i64>, Option<i64>)> {
    let woken_by_user = wake_rows
        .iter()
        .any(|w| w.sender_id.is_none() && w.kind == "chat");
    let is_plan_report_only = !wake_rows.is_empty()
        && wake_rows.iter().all(|w| {
            w.sender_id.is_none()
                && w.kind == "event"
                && w.body.starts_with(crate::tasks::PLAN_REPORT_PREFIX)
        });
    let inherited_task_id = wake_rows.last().and_then(|w| w.task_id);
    let mut ask_asker_member_id = None;
    let mut asker_stmt = conn.prepare(
        "SELECT EXISTS(
            SELECT 1 FROM tasks WHERE id = ?1 AND member_id = ?2 AND status = 'running' AND waiting_on = 'provider'
         )",
    )?;
    for w in wake_rows.iter().rev() {
        if let (Some(sender), Some(tid)) = (w.sender_id, w.task_id)
            && sender != member_id
            && asker_stmt.query_row(params![tid, sender], |r| r.get::<_, bool>(0))?
        {
            ask_asker_member_id = Some(sender);
            break;
        }
    }
    Ok((
        woken_by_user,
        is_plan_report_only,
        inherited_task_id,
        ask_asker_member_id,
    ))
}

fn window_turn_context(conn: &Connection, member_id: i64) -> Result<TurnContext> {
    let latest_wake: Option<i64> = conn
        .query_row(
            "SELECT max(message_id) FROM inbox WHERE member_id = ?1 AND wake = 1",
            [member_id],
            |r| r.get(0),
        )
        .optional()?
        .flatten();
    let Some(lw) = latest_wake else {
        return Ok(TurnContext {
            plan_mark: None,
            woken_by_user: false,
            is_plan_report_only: false,
            inherited_task_id: None,
            ask_asker_member_id: None,
        });
    };
    let prev_self_msg: i64 = conn.query_row(
        "SELECT COALESCE(max(id), 0) FROM messages WHERE member_id = ?1 AND kind = 'chat' AND id < ?2",
        params![member_id, lw],
        |r| r.get(0),
    )?;
    let wake_rows: Vec<WakeMsgRow> = conn
        .prepare(
            "SELECT msg.id, msg.member_id, msg.kind, msg.body, msg.task_id
             FROM inbox i JOIN messages msg ON msg.id = i.message_id
             WHERE i.member_id = ?1 AND i.wake = 1 AND msg.id > ?2
             ORDER BY msg.id ASC",
        )?
        .query_map(params![member_id, prev_self_msg], |r| {
            Ok(WakeMsgRow {
                id: r.get(0)?,
                sender_id: r.get(1)?,
                kind: r.get(2)?,
                body: r.get(3)?,
                task_id: r.get(4)?,
            })
        })?
        .collect::<Result<_, _>>()?;
    let (woken_by_user, is_plan_report_only, inherited_task_id, ask_asker_member_id) =
        summarize_wakes(conn, member_id, &wake_rows)?;
    Ok(TurnContext {
        plan_mark: None,
        woken_by_user,
        is_plan_report_only,
        inherited_task_id,
        ask_asker_member_id,
    })
}

impl Hub {
    fn resolve_turn_routing(
        &self,
        conn: &Connection,
        m: &Member,
        body: &str,
        start: Option<&TurnStart>,
        members: &[RoomMember],
    ) -> Result<TurnRouting> {
        if m.flow != "labels" {
            return Ok(TurnRouting {
                task_id: None,
                active_task: None,
                inherited_task_id: None,
                ask_asker_member_id: None,
                plans_to_link: Vec::new(),
            });
        }
        let ctx = match start {
            Some(s) => TurnContext {
                plan_mark: Some(s.plan_mark),
                woken_by_user: s.woken_by_user,
                is_plan_report_only: s.is_plan_report_only,
                inherited_task_id: s.inherited_task_id,
                ask_asker_member_id: s.ask_asker_member_id,
            },
            None => {
                let active = self
                    .active_turns
                    .lock()
                    .expect("active_turns")
                    .get(&m.id)
                    .cloned();
                match active {
                    Some(s) => TurnContext {
                        plan_mark: Some(s.plan_mark),
                        woken_by_user: s.woken_by_user,
                        is_plan_report_only: s.is_plan_report_only,
                        inherited_task_id: s.inherited_task_id,
                        ask_asker_member_id: s.ask_asker_member_id,
                    },
                    None => window_turn_context(conn, m.id)?,
                }
            }
        };
        let active_task = if ctx.is_plan_report_only {
            None
        } else {
            open_task_for_member(conn, m.id)?
        };
        let plans_to_link: Vec<i64> = if m.is_master {
            match ctx.plan_mark {
                Some(mark) => conn
                    .prepare(
                        "SELECT id FROM plans WHERE room_id = ?1 AND id > ?2 AND message_id IS NULL ORDER BY id ASC",
                    )?
                    .query_map(params![m.room_id, mark], |r| r.get(0))?
                    .collect::<Result<_, _>>()?,
                None => {
                    let latest_wake: i64 = conn
                        .query_row(
                            "SELECT COALESCE(max(message_id), 0) FROM inbox WHERE member_id = ?1 AND wake = 1",
                            [m.id],
                            |r| r.get(0),
                        )?;
                    conn.prepare(
                        "SELECT id FROM plans
                         WHERE room_id = ?1 AND message_id IS NULL AND reported_at IS NULL
                           AND created_at >= COALESCE((SELECT max(created_at) FROM messages WHERE room_id = ?1 AND member_id = ?2 AND kind = 'chat'), 0)
                           AND NOT EXISTS(
                               SELECT 1 FROM messages msg JOIN tasks t ON t.id = msg.task_id
                               WHERE t.plan_id = plans.id AND msg.id <= ?3
                           )
                         ORDER BY id ASC",
                    )?
                    .query_map(params![m.room_id, m.id, latest_wake], |r| r.get(0))?
                    .collect::<Result<_, _>>()?
                }
            }
        } else {
            Vec::new()
        };
        let mut task_id = if ctx.is_plan_report_only {
            None
        } else {
            active_task.or(ctx.inherited_task_id)
        };
        if ctx.woken_by_user || !plans_to_link.is_empty() {
            task_id = None;
        } else if starts_with_keyword(body, "ASK") || starts_with_keyword(body, "BLOCKED") {
            let mentions = text::mentions(body);
            let mentions_other_provider = members
                .iter()
                .any(|rm| rm.id != m.id && !rm.observer && rm.role.is_some() && mentioned(&mentions, rm));
            if !mentions_other_provider {
                task_id = None;
            }
        }
        Ok(TurnRouting {
            task_id,
            active_task,
            inherited_task_id: ctx.inherited_task_id,
            ask_asker_member_id: ctx.ask_asker_member_id,
            plans_to_link,
        })
    }

    pub(crate) fn post_member_message(
        &self,
        conn: &Connection,
        m: &Member,
        body: &str,
        reply_to: Option<i64>,
    ) -> Result<(i64, Vec<i64>)> {
        let mentions = text::mentions(body);
        let reply_author: Option<i64> = match reply_to {
            Some(id) => conn
                .query_row(
                    "SELECT member_id FROM messages WHERE id=?1 AND room_id=?2",
                    params![id, m.room_id],
                    |r| r.get(0),
                )
                .optional()?
                .flatten(),
            None => None,
        };
        let members = room_members(conn, m.room_id)?;
        let routing = self.resolve_turn_routing(conn, m, body, None, &members)?;
        let msg_id = insert_message(
            conn,
            m.room_id,
            Some(m),
            "chat",
            body,
            reply_to,
            &m.flow,
            routing.task_id,
        )?;
        for pid in &routing.plans_to_link {
            conn.execute(
                "UPDATE plans SET message_id = ?1 WHERE id = ?2 AND message_id IS NULL",
                params![msg_id, pid],
            )?;
        }
        let woken = deliver(conn, m.room_id, Some(m.id), msg_id, |rm| {
            mentioned(&mentions, rm)
                || reply_author == Some(rm.id)
                || routing.ask_asker_member_id == Some(rm.id)
        })?;
        Ok((msg_id, woken))
    }
}

pub(crate) fn insert_message(
    conn: &Connection,
    room_id: i64,
    sender: Option<&Member>,
    kind: &str,
    body: &str,
    reply_to: Option<i64>,
    flow: &str,
    task_id: Option<i64>,
) -> Result<i64> {
    let to_role_id: Option<i64> = if flow == "roles" {
        match text::mentions(body).first() {
            Some(first) => conn
                .query_row(
                    "SELECT id FROM roles WHERE lower(replace(name,' ',''))=lower(?1)",
                    [first],
                    |r| r.get(0),
                )
                .optional()?,
            None => None,
        }
    } else {
        None
    };
    conn.execute(
        "INSERT INTO messages(room_id, member_id, kind, role_name, to_role_id, reply_to_id, body, tokens, task_id) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
        params![
            room_id,
            sender.map(|m| m.id),
            kind,
            sender.and_then(|m| m.role_name.clone()),
            to_role_id,
            reply_to,
            body,
            text::estimate_tokens(body) as i64,
            task_id,
        ],
    )?;
    Ok(conn.last_insert_rowid())
}

/// Bỏ tin vào hộp thư của mọi người trong phòng trừ người gửi; `wake` quyết định ai được đánh
/// thức (người chỉ quan sát và người chưa có vai thì không bao giờ). Trả về người cần đánh thức.
pub(crate) fn deliver(
    conn: &Connection,
    room_id: i64,
    sender: Option<i64>,
    msg_id: i64,
    wake: impl Fn(&RoomMember) -> bool,
) -> Result<Vec<i64>> {
    let mut woken = vec![];
    for rm in room_members(conn, room_id)? {
        if Some(rm.id) == sender {
            continue;
        }
        let wake = !rm.observer && rm.role.is_some() && wake(&rm);
        conn.execute(
            "INSERT INTO inbox(member_id, message_id, wake) VALUES (?1, ?2, ?3)",
            params![rm.id, msg_id, wake as i64],
        )?;
        if wake {
            woken.push(rm.id);
        }
    }
    Ok(woken)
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
        &format!("{HANDOFF_EVENT_PREFIX}{tag}: {brief}"),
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
        "SELECT m.id, m.kind, COALESCE(mb.label, CASE WHEN m.kind = 'event' THEN 'Hub' ELSE 'Bạn' END), m.role_name, m.body, m.reply_to_id, m.created_at, m.task_id
         FROM messages m LEFT JOIN members mb ON mb.id = m.member_id
         WHERE m.room_id = ?1 AND m.id > ?2 AND (?3 IS NULL OR m.member_id IS NULL OR m.member_id != ?3) ORDER BY m.id",
    )?;
    let mut rows: Vec<MessageView> = stmt
        .query_map(params![room_id, after, exclude_member], |r| {
            Ok(MessageView {
                id: r.get(0)?,
                kind: r.get(1)?,
                from: r.get(2)?,
                role: r.get(3)?,
                body: r.get(4)?,
                reply_to: r.get(5)?,
                created_at: r.get(6)?,
                attachments: vec![],
                task_id: r.get(7)?,
            })
        })?
        .collect::<Result<_, _>>()?;
    if let (Some(first), Some(last)) = (rows.first().map(|m| m.id), rows.last().map(|m| m.id)) {
        let mut att_stmt = conn.prepare(
            "SELECT a.id, a.message_id, m.label, a.path, a.name, a.mime, a.bytes, a.note, a.created_at
             FROM attachments a LEFT JOIN members m ON m.id = a.member_id
             WHERE a.room_id = ?1 AND a.message_id BETWEEN ?2 AND ?3 ORDER BY a.id ASC",
        )?;
        let mut by_msg: HashMap<i64, Vec<crate::files::AttachmentView>> = HashMap::new();
        let atts = att_stmt.query_map(params![room_id, first, last], |r| {
            Ok(crate::files::AttachmentView {
                id: r.get(0)?,
                message_id: r.get(1)?,
                from: r.get(2)?,
                path: r.get(3)?,
                name: r.get(4)?,
                mime: r.get(5)?,
                bytes: r.get(6)?,
                note: r.get(7)?,
                created_at: r.get(8)?,
            })
        })?;
        for att in atts {
            let att = att?;
            if let Some(mid) = att.message_id {
                by_msg.entry(mid).or_default().push(att);
            }
        }
        for msg in &mut rows {
            if let Some(list) = by_msg.remove(&msg.id) {
                msg.attachments = list;
            }
        }
    }
    Ok(rows)
}

/// Thư mục làm việc của thành viên và thư mục dự án của phòng, nếu biết cả hai.
fn work_folders(conn: &Connection, member_id: i64) -> Result<Option<(PathBuf, PathBuf)>> {
    Ok(conn
        .query_row(
            "SELECT mb.folder, p.folder FROM members mb JOIN rooms r ON r.id = mb.room_id
             JOIN projects p ON p.id = r.project_id WHERE mb.id = ?1 AND mb.folder IS NOT NULL",
            [member_id],
            |r| Ok((r.get::<_, String>(0)?.into(), r.get::<_, String>(1)?.into())),
        )
        .optional()?)
}

/// Agent làm ở thư mục khác (worktree) không có file chỉ nằm trong dự án (`.strix/files/`
/// bị gitignore): đưa đường dẫn đầy đủ thay cho đường dẫn tương đối không mở được.
fn local_path(folders: &Option<(PathBuf, PathBuf)>, rel: &str) -> String {
    if let Some((mine, project)) = folders {
        let full = project.join(rel);
        if !mine.join(rel).exists() && full.is_file() {
            return full.to_string_lossy().replace('\\', "/");
        }
    }
    rel.to_string()
}

/// `member_id` thôi làm người ghi file (chuyển sang quan sát): bỏ chọn người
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
/// Thành viên cần đủ gói (vừa vào, vào lại hoặc vừa đổi vai) nhận thông tin phòng và
/// hướng dẫn vai; ngoài ra chỉ nhận tin mới.
#[allow(clippy::type_complexity)]
fn briefing(conn: &Connection, m: &Member) -> Result<String> {
    let full = m.needs_full;
    let (code, name, goal, mode, writer, is_writer): (
        String,
        String,
        String,
        String,
        Option<String>,
        bool,
    ) = conn.query_row(
        "SELECT r.code, r.name, r.goal, r.mode,
                CASE WHEN r.writer_member_id = ?2 THEN NULL ELSE w.label END,
                r.writer_member_id IS ?2
         FROM rooms r LEFT JOIN members w ON w.id = r.writer_member_id WHERE r.id=?1",
        params![m.room_id, m.id],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)),
    )?;
    let mut out = String::new();

    if full {
        if m.flow == "labels" {
            struct FullLabel {
                name: String,
                writes_code: bool,
                instructions: String,
            }
            out.push_str(&format!("PHÒNG {code} \"{name}\"\n"));
            if !goal.is_empty() {
                out.push_str(&format!("Mục tiêu: {goal}\n"));
            }
            let labels: Vec<FullLabel> = conn
                .prepare(
                    "SELECT l.name, l.writes_code, l.instructions
                     FROM member_labels ml JOIN labels l ON l.id = ml.label_id
                     WHERE ml.member_id = ?1 ORDER BY l.builtin DESC, l.id ASC",
                )?
                .query_map([m.id], |r| {
                    Ok(FullLabel {
                        name: r.get(0)?,
                        writes_code: r.get::<_, i64>(1)? != 0,
                        instructions: r.get(2)?,
                    })
                })?
                .collect::<Result<_, _>>()?;
            let has_code = labels.iter().any(|l| l.writes_code);
            let role_tag = if m.is_master { "Master" } else { "Thành viên" };
            let label_names = if labels.is_empty() {
                "chưa có nhãn".to_string()
            } else {
                labels
                    .iter()
                    .map(|l| l.name.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            out.push_str(&format!(
                "Bạn: {} ({role_tag}), nhãn: {label_names}, member_key = {}\n",
                m.label, m.key
            ));
            if has_code {
                out.push_str("Quyền sửa code: có (nhãn Code)\n");
            } else {
                out.push_str("Quyền sửa code: không (không được sửa file dự án; chỉ viết trong .strix/, báo Master nếu cần sửa code)\n");
            }
            let other_rows: Vec<(i64, String, bool)> = conn
                .prepare(
                    "SELECT mb.id, mb.label, r.master_member_id IS mb.id
                     FROM members mb JOIN rooms r ON r.id = mb.room_id
                     WHERE mb.room_id = ?1 AND mb.status != 'removed' AND mb.id != ?2
                     ORDER BY mb.id",
                )?
                .query_map(params![m.room_id, m.id], |r| {
                    Ok((r.get(0)?, r.get(1)?, r.get(2)?))
                })?
                .collect::<Result<_, _>>()?;
            if !other_rows.is_empty() {
                let mut label_stmt = conn.prepare(
                    "SELECT l.name FROM member_labels ml JOIN labels l ON l.id = ml.label_id
                     WHERE ml.member_id = ?1 ORDER BY l.builtin DESC, l.id ASC",
                )?;
                let mut others = Vec::with_capacity(other_rows.len());
                for (oid, olabel, is_other_master) in other_rows {
                    let onames: Vec<String> = label_stmt
                        .query_map([oid], |r| r.get(0))?
                        .collect::<Result<_, _>>()?;
                    let tag = if is_other_master { " (Master)" } else { "" };
                    let list = if onames.is_empty() {
                        "chưa có nhãn".to_string()
                    } else {
                        onames.join(", ")
                    };
                    others.push(format!("{olabel}{tag}: {list}"));
                }
                out.push_str(&format!("Thành viên khác: {}\n", others.join("; ")));
            }
            if labels.is_empty() {
                out.push_str("\nBạn chưa được gắn nhãn nào. Chờ người dùng gắn nhãn hoặc hỏi lại.\n");
            } else {
                let with_instr: Vec<&FullLabel> = labels
                    .iter()
                    .filter(|l| !l.instructions.trim().is_empty())
                    .collect();
                if !with_instr.is_empty() {
                    out.push_str("\n## Hướng dẫn nhãn của bạn\n");
                    for l in with_instr {
                        out.push_str(&format!("### {}\n{}\n", l.name, l.instructions.trim()));
                    }
                }
            }
            if m.is_master {
                out.push_str(
                    "\n## Nhiệm vụ Master\n\
                     Bạn là đầu mối nói chuyện trực tiếp với người dùng trong phòng.\n\
                     - Tự trả lời câu hỏi và tự làm việc nhỏ thuộc nhãn của bạn.\n\
                     - Việc nhiều phần hoặc cần provider khác thì tạo kế hoạch bằng `hub_tasks` (ghi rõ `label`, `title`, `brief`, `after`), rồi nói ngắn với người dùng trong câu trả lời cuối; không `@` lại việc đã giao bằng `hub_tasks`.\n\
                     - Nếu việc cần một nhãn mà chưa ai trong phòng có thì hỏi người dùng (`ASK`).\n\
                     - Tổng hợp ngắn gọn cho người dùng khi kế hoạch xong.\n",
                );
            }
        } else {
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
    }

    // Tin mới sau lần đọc trước; giữ trong ngân sách, mới nhất trước.
    let after = m.read_upto.unwrap_or(0);
    let mut msgs = load_messages(conn, m.room_id, after, Some(m.id))?;
    let folders = work_folders(conn, m.id)?;
    for a in msgs.iter_mut().flat_map(|msg| &mut msg.attachments) {
        a.path = local_path(&folders, &a.path);
    }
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

    if m.flow == "labels" {
        let open_task: Option<(i64, String, String, String)> = conn
            .query_row(
                "SELECT t.id, l.name, t.title, t.brief
                 FROM tasks t JOIN labels l ON l.id = t.label_id
                 WHERE t.member_id = ?1 AND t.status IN ('queued', 'running', 'failed')
                 ORDER BY t.id LIMIT 1",
                [m.id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .optional()?;
        if let Some((tid, tlabel, ttitle, tbrief)) = open_task {
            out.push_str(&format!("\n## Việc của bạn\n#{tid} ({tlabel}): {ttitle}\n"));
            if !tbrief.trim().is_empty() {
                out.push_str(&format!("{}\n", tbrief.trim()));
            }
            let deps: Vec<(i64, String, String, Option<String>)> = conn
                .prepare(
                    "SELECT dep.id, l.name, dep.title, dep.note
                     FROM task_deps d
                     JOIN tasks dep ON dep.id = d.depends_on
                     JOIN labels l ON l.id = dep.label_id
                     WHERE d.task_id = ?1
                     ORDER BY dep.id ASC",
                )?
                .query_map([tid], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
                .collect::<Result<_, _>>()?;
            if !deps.is_empty() {
                let mut att_stmt = conn.prepare(
                    "SELECT a.path FROM attachments a JOIN messages msg ON msg.id = a.message_id
                     WHERE msg.task_id = ?1 ORDER BY a.id ASC",
                )?;
                for (dep_id, dep_label, dep_title, dep_note) in deps {
                    let mut line = format!("- Phụ thuộc #{dep_id} ({dep_label}): {dep_title}");
                    if let Some(note) = dep_note.as_deref().map(str::trim).filter(|n| !n.is_empty())
                    {
                        line.push_str(&format!(" — {note}"));
                    }
                    let mut paths = Vec::new();
                    for raw_path in att_stmt.query_map([dep_id], |r| r.get::<_, String>(0))? {
                        let p = local_path(&folders, &raw_path?);
                        if !paths.contains(&p) {
                            paths.push(p);
                        }
                    }
                    if !paths.is_empty() {
                        line.push_str(&format!(" [Đính kèm: {}]", paths.join(", ")));
                    }
                    line.push('\n');
                    out.push_str(&line);
                }
            }
        }
    }

    let max_id: Option<i64> = conn.query_row(
        "SELECT max(id) FROM messages WHERE room_id=?1",
        [m.room_id],
        |r| r.get(0),
    )?;
    conn.execute(
        "UPDATE members SET read_upto_msg_id=?2, summary_seen_version=0 WHERE id=?1",
        params![m.id, max_id],
    )?;
    conn.execute(
        "UPDATE inbox SET delivered_at=unixepoch() WHERE member_id=?1 AND delivered_at IS NULL",
        [m.id],
    )?;
    Ok(out.trim_end().to_string())
}

// ------------------------------------------------ câu trả lời cuối của lượt

/// Mốc lúc bắt đầu một lượt agent Strix mở.
#[derive(Debug, Clone, Default)]
pub(crate) struct TurnStart {
    /// Tin mới nhất trong hộp thư của agent: sau lượt, tin tới mốc này coi như đã giao.
    pub(crate) inbox_mark: i64,
    /// Id tin mới nhất của Hub: tin agent tự gửi trong lượt nằm sau mốc này.
    message_mark: i64,
    /// Tin đánh thức đang chờ, tức lý do mở lượt.
    wakes: Vec<i64>,
    pub(crate) plan_mark: i64,
    pub(crate) woken_by_user: bool,
    pub(crate) is_plan_report_only: bool,
    pub(crate) inherited_task_id: Option<i64>,
    pub(crate) ask_asker_member_id: Option<i64>,
}

impl Hub {
    pub(crate) fn turn_start(&self, member_id: i64) -> Result<TurnStart> {
        let conn = self.conn();
        let inbox_mark = conn.query_row(
            "SELECT COALESCE(max(message_id), 0) FROM inbox WHERE member_id = ?1",
            [member_id],
            |r| r.get(0),
        )?;
        let message_mark = conn.query_row("SELECT COALESCE(max(id), 0) FROM messages", [], |r| {
            r.get(0)
        })?;
        let room_id: Option<i64> = conn
            .query_row("SELECT room_id FROM members WHERE id = ?1", [member_id], |r| {
                r.get(0)
            })
            .optional()?;
        let plan_mark: i64 = match room_id {
            Some(rid) => conn.query_row(
                "SELECT COALESCE(max(id), 0) FROM plans WHERE room_id = ?1",
                [rid],
                |r| r.get(0),
            )?,
            None => 0,
        };
        let wake_rows: Vec<WakeMsgRow> = conn
            .prepare(
                "SELECT msg.id, msg.member_id, msg.kind, msg.body, msg.task_id
                 FROM inbox i JOIN messages msg ON msg.id = i.message_id
                 WHERE i.member_id = ?1 AND i.wake = 1 AND i.delivered_at IS NULL
                 ORDER BY msg.id ASC",
            )?
            .query_map([member_id], |r| {
                Ok(WakeMsgRow {
                    id: r.get(0)?,
                    sender_id: r.get(1)?,
                    kind: r.get(2)?,
                    body: r.get(3)?,
                    task_id: r.get(4)?,
                })
            })?
            .collect::<Result<_, _>>()?;
        let wakes: Vec<i64> = wake_rows.iter().map(|w| w.id).collect();
        let (woken_by_user, is_plan_report_only, inherited_task_id, ask_asker_member_id) =
            summarize_wakes(&conn, member_id, &wake_rows)?;
        Ok(TurnStart {
            inbox_mark,
            message_mark,
            wakes,
            plan_mark,
            woken_by_user,
            is_plan_report_only,
            inherited_task_id,
            ask_asker_member_id,
        })
    }

    /// Đăng câu trả lời cuối của một lượt thành công thành tin chat của agent. Không đăng khi
    /// rỗng, trùng y nguyên một tin agent đã `hub_post` trong lượt, agent đã rời phòng, chỉ
    /// quan sát hoặc chưa có vai.
    ///
    /// Đánh thức người được `@`, không theo luật trả lời tin. Người gửi không phải Master và
    /// lượt này có tin đánh thức của agent hoặc giao việc thì đánh thức thêm Master, để nó
    /// tổng hợp cho người dùng. Chạm giới hạn tin mỗi giờ thì vẫn đăng nhưng không đánh thức
    /// ai, nên hai agent gọi qua lại sẽ tự dừng; một dòng sự kiện báo ai đã không được gọi.
    pub(crate) fn post_turn_reply(
        &self,
        member_id: i64,
        start: &TurnStart,
        reply: &str,
    ) -> Result<Option<i64>> {
        let reply = reply.trim();
        if reply.is_empty() {
            return Ok(None);
        }
        let (id, woken, room_id, body) = {
            let conn = self.conn();
            let m = member_by_id(&conn, member_id)?;
            if m.status == "removed" || m.observer || m.role_name.is_none() {
                return Ok(None);
            }
            let posted: Vec<String> = conn
                .prepare("SELECT body FROM messages WHERE member_id = ?1 AND kind = 'chat' AND id > ?2")?
                .query_map(params![m.id, start.message_mark], |r| r.get(0))?
                .collect::<Result<_, _>>()?;
            if posted.iter().any(|b| b.trim() == reply) {
                return Ok(None);
            }
            let body = cap_reply(reply);
            let members = room_members(&conn, m.room_id)?;
            let routing = self.resolve_turn_routing(&conn, &m, &body, Some(start), &members)?;
            let is_task_turn = m.flow == "labels"
                && (routing.task_id.is_some()
                    || routing.active_task.is_some()
                    || routing.inherited_task_id.is_some());
            let wake_master =
                !m.is_master && !is_task_turn && woken_by_agent(&conn, m.id, start)?;
            let muted = check_turn_limit(&conn, &m).is_err();
            let mentions = text::mentions(&body);
            let id = insert_message(
                &conn,
                m.room_id,
                Some(&m),
                "chat",
                &body,
                None,
                &m.flow,
                routing.task_id,
            )?;
            for pid in &routing.plans_to_link {
                conn.execute(
                    "UPDATE plans SET message_id = ?1 WHERE id = ?2 AND message_id IS NULL",
                    params![id, pid],
                )?;
            }
            let calls = |rm: &RoomMember| {
                mentioned(&mentions, rm)
                    || (wake_master && rm.master)
                    || routing.ask_asker_member_id == Some(rm.id)
            };
            let woken = deliver(&conn, m.room_id, Some(m.id), id, |rm| !muted && calls(rm))?;
            if muted {
                note_muted_calls(&conn, &m, calls)?;
            }
            (id, woken, m.room_id, body)
        };
        self.wake(&woken);
        if let Err(e) = self.link_prs_from_text(room_id, &body, "agent") {
            tracing::warn!("gắn PR từ tin #{id}: {e}");
        }
        Ok(Some(id))
    }
}

/// Báo trong phòng những ai câu trả lời bị chặn đã không đánh thức được, để người dùng biết
/// việc đang đứng lại.
fn note_muted_calls(
    conn: &Connection,
    sender: &Member,
    calls: impl Fn(&RoomMember) -> bool,
) -> Result<()> {
    let names: Vec<String> = room_members(conn, sender.room_id)?
        .into_iter()
        .filter(|rm| rm.id != sender.id && !rm.observer && calls(rm))
        .filter_map(|rm| rm.role.map(|r| format!("@{r}")))
        .collect();
    if !names.is_empty() {
        insert_event(
            conn,
            sender.room_id,
            &format!(
                "{} đã chạm giới hạn tin mỗi giờ của phòng: câu trả lời vẫn hiện nhưng không gọi được {}. Muốn làm tiếp thì bạn nhắn @vai.",
                sender.label,
                names.join(", ")
            ),
        )?;
    }
    Ok(())
}

/// Lượt có tin đánh thức không phải của người dùng: tin của agent, hoặc giao việc đã duyệt.
/// Tính cả tin tới giữa lượt mà agent đã đọc. Lượt chỉ do dòng của Hub mở lại (cấp quyền sau
/// lượt, Resume) thì theo người đã gọi gần nhất trước đó.
fn woken_by_agent(conn: &Connection, member_id: i64, start: &TurnStart) -> Result<bool> {
    let mut ids = start.wakes.clone();
    let mid_turn: Vec<i64> = conn
        .prepare(
            "SELECT message_id FROM inbox WHERE member_id = ?1 AND wake = 1 AND message_id > ?2 AND delivered_at IS NOT NULL",
        )?
        .query_map(params![member_id, start.inbox_mark], |r| r.get(0))?
        .collect::<Result<_, _>>()?;
    ids.extend(mid_turn);
    // 1: agent hoặc giao việc gọi; 0: người dùng gọi; NULL: dòng khác của Hub.
    const CALLER: &str = "CASE WHEN msg.member_id IS NOT NULL OR (msg.kind = 'event' AND instr(msg.body, ?2) = 1) THEN 1
                               WHEN msg.kind = 'chat' THEN 0 END";
    let mut stmt = conn.prepare(&format!(
        "SELECT {CALLER} FROM messages msg WHERE msg.id = ?1"
    ))?;
    let mut by_user = false;
    for id in ids {
        let caller: Option<Option<bool>> = stmt
            .query_row(params![id, HANDOFF_EVENT_PREFIX], |r| r.get(0))
            .optional()?;
        match caller.flatten() {
            Some(true) => return Ok(true),
            Some(false) => by_user = true,
            None => {}
        }
    }
    if by_user {
        return Ok(false);
    }
    let earlier: Option<bool> = conn
        .query_row(
            &format!(
                "SELECT {CALLER} FROM inbox i JOIN messages msg ON msg.id = i.message_id
                 WHERE i.member_id = ?1 AND i.wake = 1 AND i.message_id <= ?3 AND ({CALLER}) IS NOT NULL
                 ORDER BY i.message_id DESC LIMIT 1"
            ),
            params![member_id, HANDOFF_EVENT_PREFIX, start.inbox_mark],
            |r| r.get(0),
        )
        .optional()?;
    Ok(earlier == Some(true))
}

/// Cắt câu trả lời quá [`MAX_REPLY_TOKENS`].
fn cap_reply(reply: &str) -> String {
    const NOTE: &str = "\n\n(Strix đã cắt bớt vì câu trả lời quá dài.)";
    if text::estimate_tokens(reply) <= MAX_REPLY_TOKENS {
        return reply.to_string();
    }
    // `estimate_tokens` tính 3 ký tự một token.
    let keep = MAX_REPLY_TOKENS * 3 - NOTE.chars().count();
    let mut out: String = reply.chars().take(keep).collect();
    out.push_str(NOTE);
    out
}

// ---------------------------------------------------------------- kết nối

impl Hub {
    /// Đánh dấu mất kết nối cho phiên nghe quá [`OFFLINE_AFTER_SECS`] không gọi Hub. Phiên
    /// Hub đã cho ngủ thì không gọi là đúng, nên giữ nguyên.
    /// Trả về số thành viên vừa bị đánh dấu.
    pub fn sweep_presence(&self) -> Result<usize> {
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
        Ok(rows.len())
    }

    /// Dọn dữ liệu cũ theo quyết định lưu trữ: yêu cầu quyền sau 90 ngày, dòng inbox đã giao
    /// sau 14 ngày. Không đụng nội dung trao đổi (`messages`).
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
        let tx = conn.unchecked_transaction()?;
        let new_master = remove_inner(&tx, &m)?;
        insert_event(&tx, m.room_id, &format!("{} đã rời phòng.", m.label))?;
        if let Some(other_label) = new_master {
            insert_event(&tx, m.room_id, &format!("{other_label} tự động làm Master."))?;
        }
        let woken = if m.flow == "labels" {
            crate::tasks::on_member_removed(&tx, m.room_id, m.id)?
        } else {
            Vec::new()
        };
        tx.commit()?;
        drop(conn);
        self.wake(&woken);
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

    pub fn event(&self, room_id: i64, text: &str) -> Result<()> {
        insert_event(&self.conn(), room_id, text)?;
        Ok(())
    }
}

fn remove_inner(conn: &Connection, m: &Member) -> Result<Option<String>> {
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
    if m.flow == "labels" {
        let is_master: bool = conn.query_row(
            "SELECT master_member_id IS ?2 FROM rooms WHERE id = ?1",
            params![m.room_id, m.id],
            |r| r.get(0),
        )?;
        if is_master {
            let next: Option<(i64, String)> = conn
                .query_row(
                    "SELECT id, label FROM members WHERE room_id = ?1 AND status != 'removed' ORDER BY id LIMIT 1",
                    [m.room_id],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            conn.execute(
                "UPDATE rooms SET master_member_id = ?2 WHERE id = ?1",
                params![m.room_id, next.as_ref().map(|x| x.0)],
            )?;
            if let Some((_, other_label)) = next {
                conn.execute(
                    "UPDATE members SET summary_seen_version = -1 WHERE room_id = ?1 AND status != 'removed'",
                    [m.room_id],
                )?;
                return Ok(Some(other_label));
            }
        }
    }
    Ok(None)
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

/// Thành viên `new_id` thay `old`: nhận vai, nhãn, quyền Master/ghi file, công việc và tin đang chờ;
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
         status = CASE WHEN ?4 = 'labels' THEN 'waiting'
                       WHEN ?2 IS NULL AND ?3 = 0 THEN 'waiting_role'
                       ELSE 'waiting' END,
         summary_seen_version = -1 WHERE id = ?1",
        params![new_id, old.role_id, old.observer as i64, old.flow],
    )?;
    conn.execute(
        "UPDATE rooms SET writer_member_id = ?2 WHERE writer_member_id = ?1",
        params![old.id, new_id],
    )?;
    conn.execute(
        "UPDATE rooms SET master_member_id = ?2 WHERE master_member_id = ?1",
        params![old.id, new_id],
    )?;
    conn.execute(
        "INSERT OR IGNORE INTO member_labels(member_id, label_id)
         SELECT ?2, label_id FROM member_labels WHERE member_id = ?1",
        params![old.id, new_id],
    )?;
    conn.execute(
        "UPDATE tasks SET member_id = ?2 WHERE member_id = ?1",
        params![old.id, new_id],
    )?;
    remove_inner(conn, old)?;
    let new = member_by_id(conn, new_id)?;
    let event = if old.flow == "labels" {
        let labels: Vec<String> = conn
            .prepare(
                "SELECT l.name FROM member_labels ml JOIN labels l ON l.id = ml.label_id
                 WHERE ml.member_id = ?1 ORDER BY l.builtin DESC, l.id ASC",
            )?
            .query_map([new_id], |r| r.get(0))?
            .collect::<Result<_, _>>()?;
        match (labels.is_empty(), new.is_master) {
            (false, true) => format!("{} thay {}, nhận nhãn {} (Master).", new.label, old.label, labels.join(", ")),
            (false, false) => format!("{} thay {}, nhận nhãn {}.", new.label, old.label, labels.join(", ")),
            (true, true) => format!("{} thay {}, làm Master.", new.label, old.label),
            (true, false) => format!("{} thay {}.", new.label, old.label),
        }
    } else {
        let role = old.role_name.as_deref().unwrap_or("không vai");
        format!("{} thay {}, nhận vai {role}.", new.label, old.label)
    };
    insert_event(conn, room_id, &event)?;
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

    /// Vào phòng rồi nhận vai; trả về (member_key, id).
    fn seat(h: &Hub, code: &str, role: &str) -> (String, i64) {
        let key = join(h, code, "claude_code");
        let id = id_of(h, &key);
        h.assign_role(id, Some(role)).unwrap();
        (key, id)
    }

    /// Đọc hết hộp thư của mọi người, để chỉ tin gửi sau đó mới đánh thức.
    fn drain(h: &Hub, keys: &[&str]) {
        for k in keys {
            h.read(k).unwrap();
        }
    }

    fn woken(h: &Hub, ids: &[i64]) -> Vec<bool> {
        ids.iter().map(|id| h.has_wake(*id).unwrap()).collect()
    }

    fn last_body(h: &Hub, code: &str) -> String {
        h.messages(code, 0).unwrap().pop().unwrap().body
    }

    #[test]
    fn plain_user_message_wakes_only_the_master() {
        let h = hub();
        let code = h.create_room("", "việc", None, "review").unwrap().code;
        let (ck, c) = seat(&h, &code, "Coder");
        let (rk, r) = seat(&h, &code, "Reviewer");
        // Chưa có Master: như cũ, đánh thức mọi người có vai.
        drain(&h, &[&ck, &rk]);
        h.post_user(&code, "chào").unwrap();
        assert_eq!(woken(&h, &[c, r]), [true, true]);

        let (mk, m) = seat(&h, &code, "Master");
        drain(&h, &[&ck, &rk, &mk]);
        h.post_user(&code, "thêm nút thanh toán").unwrap();
        assert_eq!(woken(&h, &[m, c, r]), [true, false, false]);
        // Có @ thì như cũ, kể cả khi không gọi Master.
        drain(&h, &[&ck, &rk, &mk]);
        h.post_user(&code, "@Coder làm đi").unwrap();
        assert_eq!(woken(&h, &[m, c, r]), [false, true, false]);
        // Master rời phòng: lại đánh thức mọi người.
        h.remove_member(m).unwrap();
        drain(&h, &[&ck, &rk]);
        h.post_user(&code, "còn ai không").unwrap();
        assert_eq!(woken(&h, &[c, r]), [true, true]);
        let views = h.members(&code).unwrap();
        assert!(views.iter().all(|v| !v.master));
    }

    #[test]
    fn a_room_has_one_master() {
        let h = hub();
        let dir = tempfile::tempdir().unwrap();
        let code = h
            .create_room("", "việc", Some(dir.path().to_str().unwrap()), "review")
            .unwrap()
            .code;
        let (_, first) = seat(&h, &code, "Master");
        assert!(h.members(&code).unwrap()[0].master);
        let other = join(&h, &code, "claude_code");
        let other_id = id_of(&h, &other);
        // Gán vai, kể cả viết thường; mở agent mới.
        for name in ["Master", "master"] {
            let err = h.assign_role(other_id, Some(name)).unwrap_err().to_string();
            assert!(err.contains("chỉ một Master") && err.contains("Claude Code 1"), "{err}");
        }
        let launch = || h.launch_agent(&code, crate::agents::Provider::Claude, "Master", None, None);
        assert!(launch().unwrap_err().to_string().contains("chỉ một Master"));
        // Gán lại cho chính người đang giữ thì được; phòng khác có Master riêng.
        h.assign_role(first, Some("Master")).unwrap();
        let second_room = h.create_room("", "khác", None, "review").unwrap().code;
        seat(&h, &second_room, "Master");

        // Thay phiên Master mất kết nối: vai chuyển sang phiên mới.
        h.conn()
            .execute("UPDATE members SET status = 'offline' WHERE id = ?1", [first])
            .unwrap();
        assert!(launch().is_err(), "Master mất kết nối vẫn là Master của phòng");
        let invite = h.replacement_invite(first).unwrap();
        let link = invite
            .split_whitespace()
            .find(|w| w.contains("/r/"))
            .unwrap()
            .trim_end_matches(',');
        join(&h, link, "claude_code");
        let masters: Vec<i64> = h
            .members(&code)
            .unwrap()
            .into_iter()
            .filter(|m| m.master)
            .map(|m| m.id)
            .collect();
        assert_eq!(masters.len(), 1);
        assert_ne!(masters[0], first);
        // Đổi vai Master đi chỗ khác thì người khác nhận được.
        h.assign_role(masters[0], None).unwrap();
        h.assign_role(other_id, Some("Master")).unwrap();
        // Vào lại bằng member_key cũ không tạo thêm Master.
        h.join(JoinArgs {
            room: &code,
            app: "claude_code",
            label: None,
            model: None,
            folder: None,
            member_key: Some(&other),
        })
        .unwrap();
        assert_eq!(h.members(&code).unwrap().iter().filter(|m| m.master).count(), 1);
        assert!(h.create_role("MASTER", "x").is_err());
    }

    #[test]
    fn turn_reply_is_posted_and_routed() {
        let h = hub();
        let code = h.create_room("", "việc", None, "review").unwrap().code;
        let (mk, m) = seat(&h, &code, "Master");
        let (ck, c) = seat(&h, &code, "Coder");
        let (rk, r) = seat(&h, &code, "Reviewer");
        let all = [mk.as_str(), ck.as_str(), rk.as_str()];
        let ids = [m, c, r];

        // Người dùng gọi thẳng Coder: trả lời cho người dùng, không đánh thức ai.
        drain(&h, &all);
        h.post_user(&code, "@Coder sửa lỗi").unwrap();
        let turn = h.turn_start(c).unwrap();
        h.read(&ck).unwrap();
        let id = h.post_turn_reply(c, &turn, "  Đã sửa.\n").unwrap().unwrap();
        let msg = h.messages(&code, id - 1).unwrap().remove(0);
        assert_eq!(
            (msg.kind.as_str(), msg.role.as_deref(), msg.body.as_str()),
            ("chat", Some("Coder"), "Đã sửa.")
        );
        assert_eq!(woken(&h, &ids), [false, false, false]);

        // Master giao việc: chỉ vai được @ được đánh thức.
        drain(&h, &all);
        let turn = h.turn_start(m).unwrap();
        h.post_turn_reply(m, &turn, "@Coder thêm test cho phần đó.")
            .unwrap();
        assert_eq!(woken(&h, &ids), [false, true, false]);

        // Coder làm theo tin của agent: báo về thì Master được đánh thức.
        let turn = h.turn_start(c).unwrap();
        h.read(&ck).unwrap();
        drain(&h, &[&mk, &rk]);
        h.post_turn_reply(c, &turn, "Xong, 3 test.").unwrap();
        assert_eq!(woken(&h, &ids), [true, false, false]);

        // Master tổng hợp: lượt của nó do agent đánh thức, nhưng không gọi ai thì không ai chạy.
        let turn = h.turn_start(m).unwrap();
        h.read(&mk).unwrap();
        drain(&h, &[&ck, &rk]);
        h.post_turn_reply(m, &turn, "Coder đã thêm 3 test.").unwrap();
        assert_eq!(woken(&h, &ids), [false, false, false]);

        // Giao việc đã duyệt cũng tính là không phải người dùng gọi.
        drain(&h, &all);
        h.handoff(&mk, "Reviewer", "xem diff").unwrap();
        let hid = h.handoffs(&code).unwrap().pop().unwrap().id;
        h.decide_handoff(hid, true).unwrap();
        let turn = h.turn_start(r).unwrap();
        h.read(&rk).unwrap();
        drain(&h, &[&mk, &ck]);
        h.post_turn_reply(r, &turn, "Không thấy lỗi.").unwrap();
        assert_eq!(woken(&h, &ids), [true, false, false]);

        // Tin agent tới giữa lượt và đã được đọc cũng tính.
        drain(&h, &all);
        h.post_user(&code, "@Coder kiểm lại").unwrap();
        let turn = h.turn_start(c).unwrap();
        h.post_agent(&rk, "@Coder nhớ dòng 12", None).unwrap();
        h.read(&ck).unwrap();
        drain(&h, &[&mk, &rk]);
        h.post_turn_reply(c, &turn, "Đã kiểm dòng 12.").unwrap();
        assert_eq!(woken(&h, &ids), [true, false, false]);
    }

    #[test]
    fn turn_reply_is_skipped_capped_and_muted() {
        let h = hub();
        let code = h.create_room("", "việc", None, "review").unwrap().code;
        let (mk, m) = seat(&h, &code, "Master");
        let (ck, c) = seat(&h, &code, "Coder");
        drain(&h, &[&mk, &ck]);
        h.post_agent(&mk, "@Coder làm đi", None).unwrap();
        let turn = h.turn_start(c).unwrap();
        h.read(&ck).unwrap();
        h.post_agent(&ck, "DONE đã làm", None).unwrap();
        let before = h.messages(&code, 0).unwrap().len();
        // Rỗng, hoặc trùng y nguyên tin đã hub_post trong lượt.
        assert!(h.post_turn_reply(c, &turn, " \n ").unwrap().is_none());
        assert!(h.post_turn_reply(c, &turn, "DONE đã làm\n").unwrap().is_none());
        assert_eq!(h.messages(&code, 0).unwrap().len(), before);
        // Tin trùng từ lượt trước thì vẫn đăng.
        let later = h.turn_start(c).unwrap();
        assert!(h.post_turn_reply(c, &later, "DONE đã làm").unwrap().is_some());

        // Dài hơn giới hạn của hub_post vẫn đăng; quá trần thì cắt.
        let long = "x".repeat(MAX_MESSAGE_TOKENS * 3 + 30);
        h.post_turn_reply(c, &turn, &long).unwrap().unwrap();
        assert_eq!(last_body(&h, &code), long);
        h.post_turn_reply(c, &turn, &"y".repeat(MAX_REPLY_TOKENS * 4))
            .unwrap()
            .unwrap();
        let body = last_body(&h, &code);
        assert!(text::estimate_tokens(&body) <= MAX_REPLY_TOKENS);
        assert!(body.ends_with("(Strix đã cắt bớt vì câu trả lời quá dài.)"));

        // Chạm giới hạn tin mỗi giờ: người dùng vẫn thấy, không ai bị đánh thức.
        h.conn()
            .execute("UPDATE rooms SET turn_limit_per_hour = 1", [])
            .unwrap();
        drain(&h, &[&mk, &ck]);
        let id = h.post_turn_reply(c, &turn, "@Master xong rồi").unwrap().unwrap();
        assert_eq!(h.messages(&code, id - 1).unwrap()[0].body, "@Master xong rồi");
        assert_eq!(woken(&h, &[m]), [false]);
        let note = last_body(&h, &code);
        assert!(note.contains("giới hạn") && note.contains("@Master"), "{note}");
        // Không định gọi ai thì không cần báo.
        h.post_turn_reply(m, &turn, "Đang chờ.").unwrap().unwrap();
        assert_eq!(last_body(&h, &code), "Đang chờ.");

        // Chỉ quan sát, chưa có vai, đã rời phòng: không đăng.
        let turn = h.turn_start(c).unwrap();
        h.assign_role(c, None).unwrap();
        assert!(h.post_turn_reply(c, &turn, "a").unwrap().is_none());
        let newcomer = id_of(&h, &join(&h, &code, "claude_code"));
        assert!(h.post_turn_reply(newcomer, &turn, "a").unwrap().is_none());
        h.assign_role(c, Some("Coder")).unwrap();
        h.remove_member(c).unwrap();
        assert!(h.post_turn_reply(c, &turn, "a").unwrap().is_none());
    }

    /// Cấp quyền sau lượt hoặc Resume chỉ đánh thức bằng dòng của Hub: câu trả lời vẫn về
    /// Master nếu việc đó do agent giao, không về nếu người dùng gọi thẳng.
    #[test]
    fn turn_restarted_by_hub_event_keeps_its_caller() {
        let h = hub();
        let code = h.create_room("", "việc", None, "review").unwrap().code;
        let (mk, m) = seat(&h, &code, "Master");
        let (ck, c) = seat(&h, &code, "Coder");
        let rid = h.room_info(&code).unwrap().id;
        let hub_wake = || {
            let conn = h.conn();
            let msg = insert_event(&conn, rid, "Đã cấp quyền cho lệnh.").unwrap();
            conn.execute(
                "INSERT INTO inbox(member_id, message_id, wake) VALUES (?1, ?2, 1)",
                params![c, msg],
            )
            .unwrap();
        };
        let second_turn = |reply: &str| {
            drain(&h, &[&mk, &ck]);
            hub_wake();
            let turn = h.turn_start(c).unwrap();
            h.read(&ck).unwrap();
            h.post_turn_reply(c, &turn, reply).unwrap().unwrap();
            woken(&h, &[m])
        };

        drain(&h, &[&mk, &ck]);
        h.post_agent(&mk, "@Coder chạy test", None).unwrap();
        h.read(&ck).unwrap();
        assert_eq!(second_turn("test qua"), [true]);

        drain(&h, &[&mk, &ck]);
        h.post_user(&code, "@Coder chạy lại cho tôi").unwrap();
        h.read(&ck).unwrap();
        assert_eq!(second_turn("vẫn qua"), [false]);
    }

    #[test]
    fn turn_reply_links_prs() {
        let h = hub();
        let room = h.create_room("", "việc", None, "review").unwrap();
        let (_, c) = seat(&h, &room.code, "Coder");
        let turn = h.turn_start(c).unwrap();
        h.post_turn_reply(c, &turn, "Đã mở https://github.com/a/b/pull/7")
            .unwrap();
        let prs = h.room_prs(room.id).unwrap();
        assert_eq!((prs[0].repo.as_str(), prs[0].number), ("a/b", 7));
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
    fn search_finds_messages_with_or_without_marks() {
        let h = hub();
        let room = h.create_room("R", "", Some("/tmp/shop"), "review").unwrap();
        let c = join(&h, &room.code, "claude_code");
        h.assign_role(id_of(&h, &c), Some("Coder")).unwrap();
        h.read(&c).unwrap();
        h.post_user(&room.code, "Thanh toán bằng thẻ").unwrap();
        let found = h.search(&c, "thanh toan", 5).unwrap();
        assert!(found.contains("thẻ"), "{found}");
        assert!(h.search(&c, "postgres", 5).unwrap().contains("không tìm thấy"));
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
    async fn sleeping_window_can_resume() {
        let h = hub();
        let room = h.create_room("R", "việc", Some("/tmp/shop"), "review").unwrap();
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

        // Agent Strix mở không bị ảnh hưởng.
        h.conn()
            .execute("UPDATE inbox SET delivered_at = unixepoch() WHERE member_id = ?1", [lid])
            .unwrap();
        idle_for(&h, lid, IDLE_WINDOW_SECS + 60);
        assert!(h.wait(&lk, 1).await.unwrap().contains("Chưa có tin"));
        assert!(!view(&h, &room.code, lid).asleep);

        idle_for(&h, id, IDLE_WINDOW_SECS + 60);
        assert!(h.wait(&k, 1).await.unwrap().contains("Ngừng nghe"));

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
    }

    #[test]
    fn replacement_moves_role_and_writer() {
        let h = hub();
        let room = h.create_room("R", "", None, "review").unwrap();
        let old = join(&h, &room.code, "claude_code");
        let old_id = id_of(&h, &old);
        h.assign_role(old_id, Some("Coder")).unwrap();
        h.set_writer(&room.code, Some(old_id)).unwrap();
        // Tin đang chờ agent cũ được chuyển cho agent thay.
        h.read(&old).unwrap();
        h.post_user(&room.code, "@Coder sửa lỗi đăng nhập").unwrap();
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
        assert!(out.contains("sửa lỗi đăng nhập"), "{out}");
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

    fn label_id(h: &Hub, name: &str) -> i64 {
        h.list_labels()
            .unwrap()
            .into_iter()
            .find(|l| l.name == name)
            .unwrap()
            .id
    }

    fn member_key_of(h: &Hub, member_id: i64) -> String {
        h.conn()
            .query_row(
                "SELECT session_key FROM members WHERE id = ?1",
                [member_id],
                |r| r.get(0),
            )
            .unwrap()
    }

    #[test]
    fn labels_room_routing_and_turn_replies() {
        let h = hub();
        let dir = tempfile::tempdir().unwrap();
        let room = h
            .create_labels_room(
                dir.path().to_str().unwrap(),
                &[
                    NewRoomProvider {
                        provider: "claude".into(),
                        master: true,
                        label_ids: vec![label_id(&h, "Planning"), label_id(&h, "Code")],
                        model: None,
                        effort: None,
                    },
                    NewRoomProvider {
                        provider: "antigravity".into(),
                        master: false,
                        label_ids: vec![label_id(&h, "Design"), label_id(&h, "Design review")],
                        model: None,
                        effort: None,
                    },
                ],
            )
            .unwrap();
        assert_eq!(room.flow, "labels");
        let members = h.members(&room.code).unwrap();
        let claude_id = members.iter().find(|m| m.label == "Claude").unwrap().id;
        let agy_id = members.iter().find(|m| m.label == "Antigravity").unwrap().id;
        let ck = member_key_of(&h, claude_id);
        let ak = member_key_of(&h, agy_id);

        // Gói bối cảnh đầu đủ thông tin nhãn, quyền sửa code và nhiệm vụ Master.
        let c_brief = h.read(&ck).unwrap();
        assert!(c_brief.contains("Claude (Master), nhãn: Planning, Code"), "{c_brief}");
        assert!(c_brief.contains("Quyền sửa code: có"), "{c_brief}");
        assert!(c_brief.contains("## Nhiệm vụ Master"), "{c_brief}");
        let a_brief = h.read(&ak).unwrap();
        assert!(a_brief.contains("Antigravity (Thành viên), nhãn: Design, Design review"), "{a_brief}");
        assert!(a_brief.contains("Quyền sửa code: không"), "{a_brief}");
        assert!(!a_brief.contains("## Nhiệm vụ Master"), "{a_brief}");

        // Không @: chỉ đánh thức Master.
        drain(&h, &[&ck, &ak]);
        h.post_user(&room.code, "Thiết kế màn hình mới").unwrap();
        assert_eq!(woken(&h, &[claude_id, agy_id]), [true, false]);

        // @Claude / @claude: chỉ đánh thức Claude.
        drain(&h, &[&ck, &ak]);
        h.post_user(&room.code, "@claude xem giúp").unwrap();
        assert_eq!(woken(&h, &[claude_id, agy_id]), [true, false]);
        drain(&h, &[&ck, &ak]);
        h.post_user(&room.code, "@Claude kiểm tra").unwrap();
        assert_eq!(woken(&h, &[claude_id, agy_id]), [true, false]);

        // @Antigravity: chỉ đánh thức Antigravity.
        drain(&h, &[&ck, &ak]);
        h.post_user(&room.code, "@Antigravity vẽ lại nút").unwrap();
        assert_eq!(woken(&h, &[claude_id, agy_id]), [false, true]);

        // @Foo không khớp ai trong phòng dùng nhãn -> coi như không @, đánh thức Master.
        drain(&h, &[&ck, &ak]);
        h.post_user(&room.code, "@Foo làm phần này").unwrap();
        assert_eq!(woken(&h, &[claude_id, agy_id]), [true, false]);

        // Agent gửi tin bằng hub_post và post_turn_reply hoạt động bình thường dù role_id = NULL.
        drain(&h, &[&ck, &ak]);
        h.post_agent(&ck, "@Antigravity thiết kế giúp", None).unwrap();
        assert_eq!(woken(&h, &[claude_id, agy_id]), [false, true]);
        let turn = h.turn_start(agy_id).unwrap();
        h.read(&ak).unwrap();
        drain(&h, &[&ck, &ak]);
        h.post_turn_reply(agy_id, &turn, "DONE .strix/canvas/home/Main.html").unwrap();
        assert_eq!(woken(&h, &[claude_id, agy_id]), [true, false]);
    }

    #[test]
    fn master_change_leave_and_replace_in_labels_room() {
        let h = hub();
        let dir = tempfile::tempdir().unwrap();
        let room = h
            .create_labels_room(
                dir.path().to_str().unwrap(),
                &[
                    NewRoomProvider {
                        provider: "claude".into(),
                        master: true,
                        label_ids: vec![label_id(&h, "Planning"), label_id(&h, "Code")],
                        model: None,
                        effort: None,
                    },
                    NewRoomProvider {
                        provider: "antigravity".into(),
                        master: false,
                        label_ids: vec![label_id(&h, "Design")],
                        model: None,
                        effort: None,
                    },
                ],
            )
            .unwrap();
        let members = h.members(&room.code).unwrap();
        let claude_id = members.iter().find(|m| m.label == "Claude").unwrap().id;
        let agy_id = members.iter().find(|m| m.label == "Antigravity").unwrap().id;
        let ck = member_key_of(&h, claude_id);
        let ak = member_key_of(&h, agy_id);
        drain(&h, &[&ck, &ak]);

        // Đổi Master sang Antigravity.
        h.set_master(&room.code, agy_id).unwrap();
        let views = h.members(&room.code).unwrap();
        assert!(!views.iter().find(|m| m.id == claude_id).unwrap().master);
        assert!(views.iter().find(|m| m.id == agy_id).unwrap().master);
        // summary_seen_version được đặt lại -1 cho cả phòng.
        let needs_full: Vec<bool> = h
            .conn()
            .prepare("SELECT summary_seen_version < 0 FROM members WHERE room_id = ?1 ORDER BY id")
            .unwrap()
            .query_map([room.id], |r| r.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(needs_full, [true, true]);

        // Replace Antigravity (Master) -> giữ Master, nhãn, task và hộp thư.
        h.read(&ak).unwrap();
        h.post_user(&room.code, "làm tiếp phần thiết kế").unwrap();
        assert!(h.has_wake(agy_id).unwrap());
        let design_id = label_id(&h, "Design");
        h.conn()
            .execute_batch(&format!(
                "INSERT INTO plans(id, room_id) VALUES (1, {});
                 INSERT INTO tasks(id, plan_id, member_id, label_id, title)
                 VALUES (1, 1, {agy_id}, {design_id}, 'Vẽ màn hình');",
                room.id,
            ))
            .unwrap();
        let invite = h.replacement_invite(agy_id).unwrap();
        let link = invite
            .split("room_url = ")
            .nth(1)
            .unwrap()
            .split(',')
            .next()
            .unwrap();
        let brief = h
            .join(JoinArgs {
                room: link,
                app: "antigravity",
                label: Some("Tên khác"),
                model: None,
                folder: None,
                member_key: None,
            })
            .unwrap();
        assert!(brief.contains("Antigravity (Master), nhãn: Design"), "{brief}");
        assert!(brief.contains("làm tiếp phần thiết kế"), "{brief}");
        assert!(h.member(&ak).is_err());

        let new_agy = h
            .members(&room.code)
            .unwrap()
            .into_iter()
            .find(|m| m.label == "Antigravity")
            .unwrap();
        assert!(new_agy.master);
        assert_eq!(new_agy.status, "waiting");
        assert_eq!(
            new_agy.labels.iter().map(|l| l.name.as_str()).collect::<Vec<_>>(),
            ["Design"]
        );
        let task_owner: i64 = h
            .conn()
            .query_row("SELECT member_id FROM tasks WHERE id = 1", [], |r| r.get(0))
            .unwrap();
        assert_eq!(task_owner, new_agy.id);

        // Master rời phòng -> tự động chuyển Master cho Claude còn lại.
        h.read(&ck).unwrap();
        h.remove_member(new_agy.id).unwrap();
        let left = h.members(&room.code).unwrap();
        assert_eq!(left.len(), 1);
        assert_eq!(left[0].id, claude_id);
        assert!(left[0].master);
        assert!(
            h.messages(&room.code, 0)
                .unwrap()
                .iter()
                .any(|m| m.body.contains("Claude tự động làm Master."))
        );

        // Thành viên cuối rời phòng -> master_member_id về NULL.
        h.remove_member(claude_id).unwrap();
        let master_col: Option<i64> = h
            .conn()
            .query_row("SELECT master_member_id FROM rooms WHERE id = ?1", [room.id], |r| r.get(0))
            .unwrap();
        assert_eq!(master_col, None);
    }

    #[test]
    fn join_in_labels_room_enforces_one_per_provider() {
        let h = hub();
        let dir = tempfile::tempdir().unwrap();
        let room = h
            .create_labels_room(
                dir.path().to_str().unwrap(),
                &[NewRoomProvider {
                    provider: "claude".into(),
                    master: true,
                    label_ids: vec![label_id(&h, "Planning")],
                    model: None,
                    effort: None,
                }],
            )
            .unwrap();
        let claude_id = h.members(&room.code).unwrap()[0].id;
        let ck = member_key_of(&h, claude_id);

        // Provider đã có trong phòng -> từ chối kèm hướng dẫn Replace / rời phòng.
        let err = h
            .join(JoinArgs {
                room: &room.code,
                app: "claude_code",
                label: Some("Custom"),
                model: None,
                folder: None,
                member_key: None,
            })
            .unwrap_err()
            .to_string();
        assert!(err.contains("Replace") && err.contains("Claude"), "{err}");

        // Vào lại bằng member_key vẫn giữ status = waiting.
        let rejoin = h
            .join(JoinArgs {
                room: &room.code,
                app: "claude_code",
                label: None,
                model: None,
                folder: None,
                member_key: Some(&ck),
            })
            .unwrap();
        assert!(rejoin.contains(&ck));
        assert_eq!(h.members(&room.code).unwrap()[0].status, "waiting");

        // Slot Antigravity đang trống: bỏ qua custom label, ngồi chờ không có nhãn.
        let out = h
            .join(JoinArgs {
                room: &room.code,
                app: "antigravity",
                label: Some("Custom Agent Name"),
                model: None,
                folder: None,
                member_key: None,
            })
            .unwrap();
        assert!(out.contains("Bạn chưa được gắn nhãn nào"), "{out}");
        let agy = h
            .members(&room.code)
            .unwrap()
            .into_iter()
            .find(|m| m.app == "antigravity")
            .unwrap();
        assert_eq!(agy.label, "Antigravity");
        assert_eq!(agy.status, "waiting");
        assert!(agy.labels.is_empty());

        // Khi đang Replace Antigravity nhưng lại join bằng Claude (đã có mặt) -> từ chối trước khi đổi.
        let invite = h.replacement_invite(agy.id).unwrap();
        let link = invite
            .split("room_url = ")
            .nth(1)
            .unwrap()
            .split(',')
            .next()
            .unwrap();
        assert!(
            h.join(JoinArgs {
                room: link,
                app: "claude_code",
                label: None,
                model: None,
                folder: None,
                member_key: None,
            })
            .is_err()
        );
        assert_eq!(h.members(&room.code).unwrap().len(), 2);
    }

    #[test]
    fn room_defaults_picks_seed_then_latest_labels_room() {
        let h = hub();
        // Chưa có phòng dùng nhãn nào -> mặc định Claude (Planning, Code; Master) và Antigravity (Design, Design review).
        let d0 = h.room_defaults().unwrap();
        assert!(d0.from_room.is_none());
        assert_eq!(d0.providers.len(), 3);
        assert_eq!(d0.providers[0].provider, "claude");
        assert!(d0.providers[0].enabled && d0.providers[0].master);
        assert_eq!(
            d0.providers[0].label_ids,
            [label_id(&h, "Planning"), label_id(&h, "Code")]
        );
        assert_eq!(d0.providers[1].provider, "antigravity");
        assert!(d0.providers[1].enabled && !d0.providers[1].master);
        assert_eq!(
            d0.providers[1].label_ids,
            [label_id(&h, "Design"), label_id(&h, "Design review")]
        );

        // Tạo phòng dùng nhãn rồi đóng nó lại -> vẫn lấy từ phòng gần nhất (kể cả đã đóng).
        let dir = tempfile::tempdir().unwrap();
        let r1 = h
            .create_labels_room(
                dir.path().to_str().unwrap(),
                &[NewRoomProvider {
                    provider: "claude".into(),
                    master: true,
                    label_ids: vec![label_id(&h, "Testing")],
                    model: Some("opus".into()),
                    effort: Some("high".into()),
                }],
            )
            .unwrap();
        h.post_user(&r1.code, "Kiểm tra thanh toán").unwrap();
        h.conn()
            .execute("UPDATE rooms SET status = 'closed' WHERE id = ?1", [r1.id])
            .unwrap();
        let d1 = h.room_defaults().unwrap();
        assert_eq!(d1.from_room.unwrap().name, "Kiểm tra thanh toán");
        assert!(d1.providers[0].enabled && d1.providers[0].master);
        assert_eq!(d1.providers[0].label_ids, [label_id(&h, "Testing")]);
        assert_eq!(d1.providers[0].model.as_deref(), Some("opus"));
        assert_eq!(d1.providers[0].effort.as_deref(), Some("high"));
        assert!(!d1.providers[1].enabled && !d1.providers[1].master);
    }

    #[test]
    fn create_labels_room_is_atomic_and_renames_on_first_user_message() {
        let h = hub();
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().to_str().unwrap();

        // label_id không tồn tại -> không để lại phòng hay dự án trong DB.
        assert!(
            h.create_labels_room(
                folder,
                &[NewRoomProvider {
                    provider: "claude".into(),
                    master: true,
                    label_ids: vec![999_999],
                    model: None,
                    effort: None,
                }],
            )
            .is_err()
        );
        // effort không hợp lệ -> không để lại phòng.
        assert!(
            h.create_labels_room(
                folder,
                &[NewRoomProvider {
                    provider: "claude".into(),
                    master: true,
                    label_ids: vec![label_id(&h, "Code")],
                    model: None,
                    effort: Some("turbo".into()),
                }],
            )
            .is_err()
        );
        let room_count: i64 = h
            .conn()
            .query_row("SELECT count(*) FROM rooms", [], |r| r.get(0))
            .unwrap();
        let proj_count: i64 = h
            .conn()
            .query_row("SELECT count(*) FROM projects", [], |r| r.get(0))
            .unwrap();
        assert_eq!((room_count, proj_count), (0, 0));

        // 0 master -> provider đầu tiên tự làm Master.
        let room = h
            .create_labels_room(
                folder,
                &[
                    NewRoomProvider {
                        provider: "antigravity".into(),
                        master: false,
                        label_ids: vec![label_id(&h, "Design")],
                        model: None,
                        effort: None,
                    },
                    NewRoomProvider {
                        provider: "claude".into(),
                        master: false,
                        label_ids: vec![label_id(&h, "Code")],
                        model: None,
                        effort: None,
                    },
                ],
            )
            .unwrap();
        assert_eq!(room.name, "New room");
        assert!(h.members(&room.code).unwrap()[0].master);

        // Tin đầu tiên của người dùng đổi tên "New room"; tin sau không ghi đè.
        h.post_user(&room.code, "  xây màn đăng nhập mới.  ").unwrap();
        assert_eq!(h.room_info(&room.code).unwrap().name, "Xây màn đăng nhập mới");
        h.post_user(&room.code, "Tin thứ hai").unwrap();
        assert_eq!(h.room_info(&room.code).unwrap().name, "Xây màn đăng nhập mới");
    }

    #[test]
    fn create_label_validates_and_deduplicates() {
        let h = hub();
        assert!(h.create_label("   ").is_err());
        assert!(h.create_label(&"a".repeat(31)).is_err());
        assert!(h.create_label("a\nb").is_err());
        assert!(h.create_label("a\rb").is_err());

        // Trùng nhãn có sẵn (kể cả khác hoa thường / dấu cách) -> trả về bản đã có.
        let builtin = h.create_label("code review").unwrap();
        assert!(builtin.builtin);
        assert_eq!(builtin.name, "Code review");
        let builtin_no_space = h.create_label("codereview").unwrap();
        assert_eq!(builtin_no_space.id, builtin.id);

        // Tạo mới có dấu cách, tối đa 30 ký tự.
        let custom = h.create_label("  API Design  ").unwrap();
        assert!(!custom.builtin);
        assert!(!custom.writes_code);
        assert_eq!(custom.name, "API Design");
        let same = h.create_label("api design").unwrap();
        assert_eq!(same.id, custom.id);
    }

    #[test]
    fn role_writer_handoff_guardrails_reject_labels_rooms() {
        let h = hub();
        let dir = tempfile::tempdir().unwrap();
        let room = h
            .create_labels_room(
                dir.path().to_str().unwrap(),
                &[NewRoomProvider {
                    provider: "claude".into(),
                    master: true,
                    label_ids: vec![label_id(&h, "Planning")],
                    model: None,
                    effort: None,
                }],
            )
            .unwrap();
        let claude = h.members(&room.code).unwrap().remove(0);
        let ck = member_key_of(&h, claude.id);
        assert!(!claude.writer);

        assert!(h.assign_role(claude.id, Some("Coder")).is_err());
        assert!(h.assign_role(claude.id, None).is_err());
        assert!(h.set_writer(&room.code, Some(claude.id)).is_err());
        assert!(h.set_writer(&room.code, None).is_err());
        assert!(h.handoff(&ck, "Coder", "làm đi").is_err());
        // check_single_master bỏ qua phòng dùng nhãn.
        let coder_role_id: i64 = h
            .conn()
            .query_row("SELECT id FROM roles WHERE name = 'Master'", [], |r| r.get(0))
            .unwrap();
        assert!(check_single_master(&h.conn(), room.id, coder_role_id, None).is_ok());

        // Gắn thêm nhãn Code -> MemberView.writer bật lên.
        h.update_member_labels(claude.id, &[label_id(&h, "Planning"), label_id(&h, "Code")], None, None)
            .unwrap();
        assert!(h.members(&room.code).unwrap()[0].writer);
    }

}
