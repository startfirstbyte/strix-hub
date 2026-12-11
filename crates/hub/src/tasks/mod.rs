//! Kế hoạch và công việc theo nhãn (`flow = 'labels'`, #63):
//! Master chia yêu cầu thành danh sách việc (`hub_tasks`), Hub tự điều phối các việc đã
//! đủ phụ thuộc tới đúng provider, gom hoạt động của lượt vào thẻ việc và báo Master khi
//! kế hoạch hoàn tất hoặc bị chặn.

use std::{
    collections::{HashMap, HashSet, hash_map::Entry},
    time::Instant,
};

use anyhow::{Result, anyhow, bail};
use rmcp::schemars;
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};

use crate::{
    agents::Provider,
    activity::{DoneTool, MAX_RECENT, Step},
    hub::{
        Hub, TurnStart, deliver, insert_message, mentioned, room_id,
        room_members, starts_with_keyword,
    },
    permissions::{REQUEST_TTL_SECS, has_pending_for_member},
    text,
};

/// Số việc chưa kết thúc tối đa trong một phòng.
pub const MAX_OPEN_TASKS: usize = 20;
/// Mở đầu tin sự kiện báo tổng kết kế hoạch cho Master.
pub const PLAN_REPORT_PREFIX: &str = "Kế hoạch #";

const MAX_NOTE_CHARS: usize = 200;

#[derive(Debug, Clone, Deserialize, schemars::JsonSchema)]
pub struct TaskSpec {
    /// Nhãn tham chiếu ngắn trong cùng đợt `hub_tasks`, để việc khác ghi trong `after`.
    #[serde(rename = "ref")]
    pub ref_id: Option<String>,
    /// Tên nhãn công việc (Planning, Code, Design...).
    pub label: String,
    /// Provider chỉ định (claude hoặc antigravity); bỏ trống để Hub chọn theo nhãn.
    pub provider: Option<String>,
    /// Tiêu đề ngắn của việc.
    pub title: String,
    /// Yêu cầu chi tiết cho provider.
    pub brief: Option<String>,
    /// Danh sách `ref` trong đợt hoặc `#id` / `id` của việc đã có trong phòng cần xong trước.
    pub after: Option<Vec<String>>,
}

#[derive(Debug, Clone, Serialize)]
pub struct TaskView {
    pub id: i64,
    pub member_id: i64,
    pub provider: String,
    pub label: String,
    pub title: String,
    pub brief: String,
    pub state: String,
    pub waiting_for: Option<String>,
    pub note: Option<String>,
    pub run_seconds: i64,
    pub tool_count: i64,
    pub steps: Vec<Step>,
    pub tools: Vec<DoneTool>,
}

#[derive(Debug, Clone, Serialize)]
pub struct PlanView {
    pub id: i64,
    pub message_id: Option<i64>,
    pub created_at: i64,
    pub tasks: Vec<TaskView>,
}

fn one_line(s: &str, max_chars: usize) -> String {
    let flat = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.chars().count() <= max_chars {
        flat
    } else {
        let mut cut: String = flat.chars().take(max_chars.saturating_sub(1)).collect();
        cut = cut.trim_end().to_string();
        cut.push('…');
        cut
    }
}

fn short_summary(s: &str) -> Option<String> {
    let out = one_line(s, MAX_NOTE_CHARS);
    (!out.is_empty()).then_some(out)
}

/// Dữ kiện cuối lượt dùng để quyết định trạng thái việc đang mở của agent.
pub(crate) struct TaskTurnInput<'a> {
    /// Lượt bị dừng (Restart, Resume, xoá khỏi phòng) hoặc người dùng đã mở lại agent.
    pub stopped: bool,
    /// Lỗi của lượt (nếu có).
    pub error: Option<&'a str>,
    /// Agent còn yêu cầu quyền đang chờ duyệt (chưa quá hạn).
    pub has_pending_permission: bool,
    /// Trong lượt agent đã gọi `hub_task_update` cho chính việc này.
    pub mcp_updated_this_task: bool,
    /// Câu trả lời cuối của lượt.
    pub reply: Option<&'a str>,
}

/// Cách chuyển trạng thái việc sau lượt (kết quả của `decide_task_turn`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum TaskTurnDecision {
    /// Lượt bị dừng: đưa việc về `queued` và gọi lại agent.
    Requeue,
    /// Lượt lỗi hoặc phản hồi rỗng: việc `failed` kèm ghi chú.
    Fail { note: String },
    /// Còn yêu cầu quyền đang chờ: giữ `running`, người dùng duyệt xong sẽ chạy tiếp.
    KeepRunningPendingPermission,
    /// Agent đã tự cập nhật qua `hub_task_update`: giữ nguyên.
    KeepMcpUpdate,
    /// Câu trả lời bắt đầu bằng `ASK`: việc `running` và chờ người khác (xem `ask_waiting_on`).
    Ask { note: Option<String> },
    /// Câu trả lời bắt đầu bằng `BLOCKED`: việc `blocked`.
    Blocked { note: Option<String> },
    /// Câu trả lời bình thường: việc `done`.
    Done { note: Option<String> },
}

/// Quyết định chuyển trạng thái việc sau lượt. Thứ tự ưu tiên: dừng, lỗi, quyền đang chờ,
/// `hub_task_update` trong lượt, rồi tới câu trả lời (`ASK`, `BLOCKED`, rỗng, xong).
pub(crate) fn decide_task_turn(input: &TaskTurnInput) -> TaskTurnDecision {
    if input.stopped {
        return TaskTurnDecision::Requeue;
    }
    if let Some(err) = input.error {
        return TaskTurnDecision::Fail {
            note: short_summary(err).unwrap_or_else(|| "Lượt chạy thất bại".into()),
        };
    }
    if input.has_pending_permission {
        return TaskTurnDecision::KeepRunningPendingPermission;
    }
    if input.mcp_updated_this_task {
        return TaskTurnDecision::KeepMcpUpdate;
    }
    decide_task_reply(input.reply)
}

fn decide_task_reply(reply: Option<&str>) -> TaskTurnDecision {
    let Some(r) = reply.filter(|s| !s.trim().is_empty()) else {
        return TaskTurnDecision::Fail {
            note: "Phản hồi rỗng".into(),
        };
    };
    let note = short_summary(r);
    if starts_with_keyword(r, "ASK") {
        TaskTurnDecision::Ask { note }
    } else if starts_with_keyword(r, "BLOCKED") {
        TaskTurnDecision::Blocked { note }
    } else {
        TaskTurnDecision::Done { note }
    }
}

/// Việc `ASK` đang chờ ai: provider khác nếu câu hỏi @ nhắc tới, không thì người dùng.
fn ask_waiting_on(mentions_other_provider: bool) -> &'static str {
    if mentions_other_provider {
        "provider"
    } else {
        "user"
    }
}

#[derive(Clone)]
enum DepTarget {
    InBatch(usize),
    Existing(i64),
}

struct PreparedTask {
    member_id: i64,
    label_id: i64,
    ref_tag: String,
    title: String,
    brief: String,
    deps: Vec<DepTarget>,
}

/// Kiểm tra chu trình trong đồ thị phụ thuộc nội bộ của một đợt tạo việc.
fn has_cycle(deps: &[Vec<usize>]) -> bool {
    // 0 = chưa thăm, 1 = đang thăm, 2 = đã xong.
    fn visit(u: usize, deps: &[Vec<usize>], state: &mut [u8]) -> bool {
        state[u] = 1;
        for &v in &deps[u] {
            if state[v] == 1 || (state[v] == 0 && visit(v, deps, state)) {
                return true;
            }
        }
        state[u] = 2;
        false
    }
    let mut state = vec![0u8; deps.len()];
    (0..deps.len()).any(|i| state[i] == 0 && visit(i, deps, &mut state))
}

/// Huỷ dây chuyền mọi việc chưa xong (`status NOT IN ('done','cancelled')`) phụ thuộc vào các việc trong `seeds`.
fn cascade_cancel_dependents(conn: &Connection, room_id: i64, seeds: &[i64]) -> Result<usize> {
    let mut queue: Vec<i64> = seeds.to_vec();
    let mut seen: HashSet<i64> = seeds.iter().copied().collect();
    let mut cancelled = 0usize;
    let mut dep_stmt = conn.prepare(
        "SELECT t.id FROM task_deps d
         JOIN tasks t ON t.id = d.task_id
         JOIN plans p ON p.id = t.plan_id
         WHERE p.room_id = ?1 AND d.depends_on = ?2 AND t.status NOT IN ('done', 'cancelled')",
    )?;
    let mut upd_stmt = conn.prepare(
        "UPDATE tasks
         SET status = 'cancelled', waiting_on = NULL, finished_at = COALESCE(finished_at, unixepoch())
         WHERE id = ?1 AND status NOT IN ('done', 'cancelled')",
    )?;
    while let Some(parent_id) = queue.pop() {
        let children: Vec<i64> = dep_stmt
            .query_map(params![room_id, parent_id], |r| r.get(0))?
            .collect::<Result<_, _>>()?;
        for cid in children {
            if seen.insert(cid) {
                cancelled += upd_stmt.execute([cid])?;
                queue.push(cid);
            }
        }
    }
    Ok(cancelled)
}

/// Việc vừa được đánh `done` giữa lượt: câu trả lời cuối của người làm chưa đăng, nên việc phụ
/// thuộc và báo cáo kế hoạch đợi tới khi lượt đó chốt. Bảng tạm, vì Hub khởi động lại thì không
/// còn lượt nào đang chạy.
pub(crate) fn create_pending_results_table(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        "CREATE TEMP TABLE IF NOT EXISTS pending_results (
             task_id INTEGER NOT NULL UNIQUE,
             member_id INTEGER NOT NULL
         )",
    )?;
    Ok(())
}

/// Việc thành viên đánh `done` gần nhất trong lượt đang chạy (`rowid` giữ thứ tự ghi).
pub(crate) fn pending_result_for_member(conn: &Connection, member_id: i64) -> Result<Option<i64>> {
    Ok(conn
        .query_row(
            "SELECT task_id FROM temp.pending_results WHERE member_id = ?1 ORDER BY rowid DESC LIMIT 1",
            [member_id],
            |r| r.get(0),
        )
        .optional()?)
}

fn dispatch_ready_tasks_for(
    conn: &Connection,
    room_id: i64,
    just_settled: Option<i64>,
) -> Result<Vec<i64>> {
    let mut busy_members: HashSet<i64> = conn
        .prepare(
            "SELECT DISTINCT t.member_id FROM tasks t
             JOIN plans p ON p.id = t.plan_id
             WHERE p.room_id = ?1 AND t.status IN ('queued', 'running', 'failed')",
        )?
        .query_map([room_id], |r| r.get(0))?
        .collect::<Result<_, _>>()?;

    struct Candidate {
        id: i64,
        member_id: i64,
        label_name: String,
        title: String,
        member_label: String,
        member_status: String,
        observer: bool,
        launched: bool,
        has_label: bool,
    }

    let candidates: Vec<Candidate> = conn
        .prepare(
            "SELECT t.id, t.member_id, l.name, t.title,
                    m.label, m.status, m.observer, m.launched_by_hub,
                    EXISTS(SELECT 1 FROM member_labels ml WHERE ml.member_id = t.member_id AND ml.label_id = t.label_id)
             FROM tasks t
             JOIN plans p ON p.id = t.plan_id
             JOIN members m ON m.id = t.member_id
             JOIN labels l ON l.id = t.label_id
             WHERE p.room_id = ?1
               AND t.status = 'todo'
               AND m.status != 'removed'
               AND NOT EXISTS(
                   SELECT 1 FROM task_deps d JOIN tasks dep ON dep.id = d.depends_on
                   WHERE d.task_id = t.id
                     AND (dep.status != 'done' OR dep.id IN (SELECT task_id FROM temp.pending_results))
               )
             ORDER BY t.id ASC",
        )?
        .query_map([room_id], |r| {
            Ok(Candidate {
                id: r.get(0)?,
                member_id: r.get(1)?,
                label_name: r.get(2)?,
                title: r.get(3)?,
                member_label: r.get(4)?,
                member_status: r.get(5)?,
                observer: r.get::<_, i64>(6)? != 0,
                launched: r.get::<_, i64>(7)? != 0,
                has_label: r.get::<_, i64>(8)? != 0,
            })
        })?
        .collect::<Result<_, _>>()?;

    let mut woken = Vec::new();
    for c in candidates {
        if !c.has_label {
            conn.execute(
                "UPDATE tasks SET status = 'blocked', waiting_on = NULL, note = 'Thành viên không còn nhãn này'
                 WHERE id = ?1",
                [c.id],
            )?;
            continue;
        }
        if c.observer {
            continue;
        }
        if c.launched && c.member_status == "working" && just_settled != Some(c.member_id) {
            continue;
        }
        if busy_members.contains(&c.member_id) {
            continue;
        }
        busy_members.insert(c.member_id);
        conn.execute(
            "UPDATE tasks SET status = 'queued', waiting_on = NULL WHERE id = ?1",
            [c.id],
        )?;
        let body = format!("Việc #{} cho @{} ({}): {}", c.id, c.member_label, c.label_name, c.title);
        let msg_id = insert_message(conn, room_id, None, "event", &body, None, "labels", Some(c.id))?;
        let delivered = deliver(conn, room_id, None, msg_id, |rm| rm.id == c.member_id)?;
        for id in delivered {
            if !woken.contains(&id) {
                woken.push(id);
            }
        }
    }
    Ok(woken)
}

/// Kiểm tra các kế hoạch chưa báo cáo: nếu có việc bị chặn hoặc mọi việc đã kết thúc
/// (`done` / `cancelled` / `blocked`), ghi nhận `reported_at` và báo riêng cho Master.
pub(crate) fn check_plan_completion(conn: &Connection, room_id: i64) -> Result<Vec<i64>> {
    let plan_ids: Vec<i64> = conn
        .prepare(
            "SELECT id FROM plans WHERE room_id = ?1 AND reported_at IS NULL
               AND NOT EXISTS(
                   SELECT 1 FROM tasks t JOIN temp.pending_results r ON r.task_id = t.id
                   WHERE t.plan_id = plans.id
               )
             ORDER BY id ASC",
        )?
        .query_map([room_id], |r| r.get(0))?
        .collect::<Result<_, _>>()?;
    if plan_ids.is_empty() {
        return Ok(Vec::new());
    }
    let master_id: Option<i64> = conn
        .query_row("SELECT master_member_id FROM rooms WHERE id = ?1", [room_id], |r| r.get(0))
        .optional()?
        .flatten();

    struct PlanTaskRow {
        id: i64,
        title: String,
        status: String,
        note: Option<String>,
    }

    let mut task_stmt = conn.prepare(
        "SELECT id, title, status, note FROM tasks WHERE plan_id = ?1 ORDER BY id ASC",
    )?;
    let mut woken = Vec::new();
    for pid in plan_ids {
        let tasks: Vec<PlanTaskRow> = task_stmt
            .query_map([pid], |r| {
                Ok(PlanTaskRow {
                    id: r.get(0)?,
                    title: r.get(1)?,
                    status: r.get(2)?,
                    note: r.get(3)?,
                })
            })?
            .collect::<Result<_, _>>()?;
        if tasks.is_empty() {
            continue;
        }
        let any_blocked = tasks.iter().any(|t| t.status == "blocked");
        let all_terminal = tasks
            .iter()
            .all(|t| matches!(t.status.as_str(), "done" | "cancelled" | "blocked"));
        if !any_blocked && !all_terminal {
            continue;
        }
        conn.execute(
            "UPDATE plans SET reported_at = unixepoch() WHERE id = ?1",
            [pid],
        )?;
        let heading = if any_blocked {
            "bị chặn"
        } else if tasks.iter().all(|t| t.status == "cancelled") {
            "đã huỷ"
        } else {
            "đã xong"
        };
        let parts: Vec<String> = tasks
            .iter()
            .map(|t| match t.note.as_deref().map(str::trim).filter(|n| !n.is_empty()) {
                Some(n) if t.status == "blocked" => {
                    format!("#{} {} ({}: {})", t.id, t.title, t.status, one_line(n, 80))
                }
                _ => format!("#{} {} ({})", t.id, t.title, t.status),
            })
            .collect();
        let body = format!("{PLAN_REPORT_PREFIX}{pid} {heading}: {}", parts.join(", "));
        let msg_id = insert_message(conn, room_id, None, "event", &body, None, "labels", None)?;
        let delivered = deliver(conn, room_id, None, msg_id, |rm| master_id == Some(rm.id))?;
        for id in delivered {
            if !woken.contains(&id) {
                woken.push(id);
            }
        }
    }
    Ok(woken)
}

fn dispatch_and_report_for(
    conn: &Connection,
    room_id: i64,
    just_settled: Option<i64>,
) -> Result<Vec<i64>> {
    let mut woken = dispatch_ready_tasks_for(conn, room_id, just_settled)?;
    for id in check_plan_completion(conn, room_id)? {
        if !woken.contains(&id) {
            woken.push(id);
        }
    }
    Ok(woken)
}

fn dispatch_and_report(conn: &Connection, room_id: i64) -> Result<Vec<i64>> {
    dispatch_and_report_for(conn, room_id, None)
}

/// Thành viên rời phòng dùng nhãn: huỷ mọi việc mở của thành viên đó, huỷ dây chuyền việc phụ thuộc và báo kết quả kế hoạch.
pub(crate) fn on_member_removed(
    conn: &Connection,
    room_id: i64,
    member_id: i64,
) -> Result<Vec<i64>> {
    let open_ids: Vec<i64> = conn
        .prepare(
            "SELECT t.id FROM tasks t JOIN plans p ON p.id = t.plan_id
             WHERE p.room_id = ?1 AND t.member_id = ?2 AND t.status NOT IN ('done', 'cancelled')",
        )?
        .query_map(params![room_id, member_id], |r| r.get(0))?
        .collect::<Result<_, _>>()?;
    if !open_ids.is_empty() {
        let mut upd = conn.prepare(
            "UPDATE tasks
             SET status = 'cancelled', waiting_on = NULL, finished_at = COALESCE(finished_at, unixepoch())
             WHERE id = ?1",
        )?;
        for &tid in &open_ids {
            upd.execute([tid])?;
        }
        cascade_cancel_dependents(conn, room_id, &open_ids)?;
    }
    dispatch_and_report(conn, room_id)
}

/// Nhãn thành viên đổi: các việc `todo` gán cho thành viên dùng nhãn vừa bị gỡ chuyển sang `blocked`.
pub(crate) fn on_member_labels_changed(
    conn: &Connection,
    room_id: i64,
    member_id: i64,
    label_ids: &[i64],
) -> Result<Vec<i64>> {
    let todos: Vec<(i64, i64)> = conn
        .prepare(
            "SELECT t.id, t.label_id FROM tasks t JOIN plans p ON p.id = t.plan_id
             WHERE p.room_id = ?1 AND t.member_id = ?2 AND t.status = 'todo'",
        )?
        .query_map(params![room_id, member_id], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<Result<_, _>>()?;
    for (tid, lid) in todos {
        if !label_ids.contains(&lid) {
            conn.execute(
                "UPDATE tasks SET status = 'blocked', waiting_on = NULL, note = 'Thành viên không còn nhãn này'
                 WHERE id = ?1",
                [tid],
            )?;
        }
    }
    dispatch_and_report(conn, room_id)
}

fn find_target_provider(
    conn: &Connection,
    room_id: i64,
    task_id: i64,
    owner_id: i64,
    note: Option<&str>,
) -> Result<Option<String>> {
    let members = room_members(conn, room_id)?;
    let match_in = |text: &str| -> Option<String> {
        let mentions = text::mentions(text);
        for name in &mentions {
            if let Some(rm) = members.iter().find(|rm| {
                rm.id != owner_id
                    && !rm.observer
                    && rm.role.as_deref().is_some_and(|r| text::same_name(name, r))
            }) {
                return rm.role.clone();
            }
        }
        None
    };
    if let Some(n) = note
        && let Some(found) = match_in(n)
    {
        return Ok(Some(found));
    }
    let last_body: Option<String> = conn
        .query_row(
            "SELECT body FROM messages WHERE task_id = ?1 AND member_id = ?2 ORDER BY id DESC LIMIT 1",
            params![task_id, owner_id],
            |r| r.get(0),
        )
        .optional()?;
    Ok(last_body.as_deref().and_then(match_in))
}

/// Thành viên còn hoạt động (không phải quan sát viên) của phòng, kèm các nhãn đang giữ.
struct TaskCandidate {
    id: i64,
    provider: Option<Provider>,
    is_master: bool,
    label_ids: Vec<i64>,
}

/// Dữ liệu phòng cần để phân giải một đợt tạo việc: nhãn và thành viên ứng viên.
struct TaskRoom {
    labels: Vec<(i64, String)>,
    members: Vec<TaskCandidate>,
}

/// Số việc chưa kết thúc (`done`/`cancelled` không tính) trong phòng.
fn count_open_tasks(conn: &Connection, room_id: i64) -> Result<usize> {
    let n: i64 = conn.query_row(
        "SELECT count(*) FROM tasks t JOIN plans p ON p.id = t.plan_id
         WHERE p.room_id = ?1 AND t.status NOT IN ('done', 'cancelled')",
        [room_id],
        |r| r.get(0),
    )?;
    Ok(n as usize)
}

/// Bước 1: tải nhãn và thành viên ứng viên (kèm nhãn của họ, một truy vấn cho cả phòng).
fn load_task_room(conn: &Connection, room_id: i64) -> Result<TaskRoom> {
    let labels: Vec<(i64, String)> = conn
        .prepare("SELECT id, name FROM labels ORDER BY id ASC")?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<Result<_, _>>()?;

    let mut members: Vec<TaskCandidate> = conn
        .prepare(
            "SELECT mb.id, mb.app, r.master_member_id IS mb.id
             FROM members mb JOIN rooms r ON r.id = mb.room_id
             WHERE mb.room_id = ?1 AND mb.status != 'removed' AND mb.observer = 0
             ORDER BY mb.id ASC",
        )?
        .query_map([room_id], |r| {
            Ok(TaskCandidate {
                id: r.get(0)?,
                provider: Provider::parse(&r.get::<_, String>(1)?).ok(),
                is_master: r.get(2)?,
                label_ids: Vec::new(),
            })
        })?
        .collect::<Result<_, _>>()?;

    let member_labels: Vec<(i64, i64)> = conn
        .prepare(
            "SELECT ml.member_id, ml.label_id FROM member_labels ml
             JOIN members mb ON mb.id = ml.member_id
             WHERE mb.room_id = ?1 AND mb.status != 'removed' AND mb.observer = 0",
        )?
        .query_map([room_id], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<Result<_, _>>()?;
    for (member_id, label_id) in member_labels {
        if let Some(c) = members.iter_mut().find(|c| c.id == member_id) {
            c.label_ids.push(label_id);
        }
    }
    Ok(TaskRoom { labels, members })
}

/// Bước 2: kiểm tra đợt việc và phân giải người làm, phụ thuộc; không ghi gì vào DB.
fn prepare_tasks(
    conn: &Connection,
    room_id: i64,
    specs: &[TaskSpec],
    room: &TaskRoom,
) -> Result<Vec<PreparedTask>> {
    // Lượt 1: tiêu đề, ref, nhãn, người làm (lỗi báo theo thứ tự việc).
    let mut ref_to_idx: HashMap<String, usize> = HashMap::new();
    let mut prepared: Vec<PreparedTask> = Vec::with_capacity(specs.len());
    for (idx, spec) in specs.iter().enumerate() {
        let title = spec.title.trim();
        if title.is_empty() {
            bail!("việc cần có tiêu đề");
        }
        let ref_opt = spec
            .ref_id
            .as_deref()
            .map(str::trim)
            .filter(|r| !r.is_empty());
        if let Some(r) = ref_opt
            && ref_to_idx.insert(r.to_string(), idx).is_some()
        {
            bail!("ref \"{r}\" bị trùng");
        }

        let raw_label = spec.label.trim();
        let Some((label_id, label_name)) = room
            .labels
            .iter()
            .find(|(_, name)| text::same_name(raw_label, name))
            .cloned()
        else {
            bail!("không ai có nhãn {raw_label}; hỏi người dùng (ASK)");
        };

        let provider_opt = spec
            .provider
            .as_deref()
            .map(str::trim)
            .filter(|p| !p.is_empty());
        let member_id = if let Some(p_str) = provider_opt {
            let wanted = Provider::parse(p_str)?;
            room.members
                .iter()
                .find(|c| c.provider == Some(wanted) && c.label_ids.contains(&label_id))
                .map(|c| c.id)
                .ok_or_else(|| anyhow!("không ai có nhãn {raw_label}; hỏi người dùng (ASK)"))?
        } else {
            let matches: Vec<&TaskCandidate> = room
                .members
                .iter()
                .filter(|c| c.label_ids.contains(&label_id))
                .collect();
            match matches.len() {
                0 => bail!("không ai có nhãn {raw_label}; hỏi người dùng (ASK)"),
                1 => matches[0].id,
                // Nhiều người cùng nhãn: ưu tiên người không phải Master.
                _ => matches
                    .iter()
                    .find(|c| !c.is_master)
                    .unwrap_or(&matches[0])
                    .id,
            }
        };

        prepared.push(PreparedTask {
            member_id,
            label_id,
            ref_tag: ref_opt.unwrap_or(&label_name).to_string(),
            title: title.to_string(),
            brief: spec.brief.as_deref().map(str::trim).unwrap_or("").to_string(),
            deps: Vec::new(),
        });
    }

    // Lượt 2: phụ thuộc. `ref` trong đợt ưu tiên hơn `#N`/`N` của việc có sẵn.
    let mut batch_edges: Vec<Vec<usize>> = vec![Vec::new(); specs.len()];
    // Trạng thái việc có sẵn tra theo ID (None = không có trong phòng), mỗi ID tra một lần.
    let mut existing_cache: HashMap<i64, Option<String>> = HashMap::new();
    let mut existing_stmt = conn.prepare(
        "SELECT t.status FROM tasks t JOIN plans p ON p.id = t.plan_id
         WHERE t.id = ?1 AND p.room_id = ?2",
    )?;
    for (idx, (spec, task)) in specs.iter().zip(prepared.iter_mut()).enumerate() {
        let Some(after) = &spec.after else { continue };
        let mut seen_existing: HashSet<i64> = HashSet::new();
        for raw in after {
            let item = raw.trim();
            if item.is_empty() {
                continue;
            }
            if let Some(&dep_idx) = ref_to_idx.get(item) {
                if dep_idx == idx {
                    bail!("việc \"{}\" không thể phụ thuộc chính nó", task.title);
                }
                if !batch_edges[idx].contains(&dep_idx) {
                    batch_edges[idx].push(dep_idx);
                    task.deps.push(DepTarget::InBatch(dep_idx));
                }
            } else {
                let parsed = item
                    .strip_prefix('#')
                    .unwrap_or(item)
                    .parse::<i64>()
                    .map_err(|_| anyhow!("không tìm thấy việc phụ thuộc \"{item}\" trong phòng"))?;
                let status = match existing_cache.entry(parsed) {
                    Entry::Occupied(e) => e.into_mut(),
                    Entry::Vacant(e) => e.insert(
                        existing_stmt
                            .query_row(params![parsed, room_id], |r| r.get::<_, String>(0))
                            .optional()?,
                    ),
                };
                let Some(st) = status else {
                    bail!("không tìm thấy việc phụ thuộc \"{item}\" trong phòng");
                };
                if st == "cancelled" {
                    bail!("việc phụ thuộc #{parsed} đã bị huỷ");
                }
                if seen_existing.insert(parsed) {
                    task.deps.push(DepTarget::Existing(parsed));
                }
            }
        }
    }
    drop(existing_stmt);

    // Chỉ kiểm chu trình trên cạnh trong đợt: việc có sẵn đã tồn tại nên không thể quay lại đợt mới.
    if has_cycle(&batch_edges) {
        bail!("phát hiện vòng phụ thuộc trong danh sách việc");
    }
    Ok(prepared)
}

/// Bước 3: một transaction ghi kế hoạch, các việc và cạnh phụ thuộc rồi commit.
/// Lỗi giữa chừng thì transaction bị bỏ (rollback), DB không đổi.
fn insert_plan(conn: &Connection, room_id: i64, prepared: &[PreparedTask]) -> Result<String> {
    let tx = conn.unchecked_transaction()?;
    tx.execute("INSERT INTO plans(room_id) VALUES (?1)", [room_id])?;
    let plan_id = tx.last_insert_rowid();
    let mut task_ids = Vec::with_capacity(prepared.len());
    let mut summary_parts = Vec::with_capacity(prepared.len());
    for p in prepared {
        tx.execute(
            "INSERT INTO tasks(plan_id, member_id, label_id, title, brief, status)
             VALUES (?1, ?2, ?3, ?4, ?5, 'todo')",
            params![plan_id, p.member_id, p.label_id, p.title, p.brief],
        )?;
        let tid = tx.last_insert_rowid();
        task_ids.push(tid);
        summary_parts.push(format!("#{tid} ({})", p.ref_tag));
    }
    for (idx, p) in prepared.iter().enumerate() {
        let tid = task_ids[idx];
        for dep in &p.deps {
            let dep_id = match dep {
                DepTarget::InBatch(didx) => task_ids[*didx],
                DepTarget::Existing(eid) => *eid,
            };
            tx.execute(
                "INSERT OR IGNORE INTO task_deps(task_id, depends_on) VALUES (?1, ?2)",
                params![tid, dep_id],
            )?;
        }
    }
    // Master do Strix mở: Hub giao việc khi lượt của Master kết thúc.
    tx.commit()?;
    Ok(format!("đã tạo việc {}", summary_parts.join(", ")))
}

impl Hub {
    /// Công cụ MCP `hub_tasks`: Master tạo kế hoạch gồm một hoặc nhiều việc theo nhãn.
    pub fn create_tasks(&self, key: &str, specs: &[TaskSpec]) -> Result<String> {
        let m = self.member(key)?;
        if m.flow != "labels" {
            bail!("chỉ phòng dùng nhãn mới tạo được việc");
        }
        if !m.is_master {
            bail!("chỉ Master mới được tạo việc");
        }
        if specs.is_empty() {
            bail!("cần ít nhất một việc");
        }
        // Một lần giữ khóa DB cho cả ba bước: kiểm tra và ghi không bị xen giữa.
        let conn = self.conn();
        let open_count = count_open_tasks(&conn, m.room_id)?;
        if open_count + specs.len() > MAX_OPEN_TASKS {
            bail!(
                "phòng đang có {open_count} việc chưa xong; tối đa {MAX_OPEN_TASKS} việc mở cùng lúc"
            );
        }
        let room = load_task_room(&conn, m.room_id)?;
        let prepared = prepare_tasks(&conn, m.room_id, specs, &room)?;
        insert_plan(&conn, m.room_id, &prepared)
    }

    /// Công cụ MCP `hub_task_update`: cập nhật trạng thái một việc đang làm.
    pub fn update_task(
        &self,
        key: &str,
        task_id: i64,
        state: &str,
        waiting_on: Option<&str>,
        note: Option<&str>,
    ) -> Result<String> {
        let m = self.member(key)?;
        if !matches!(state, "done" | "waiting" | "blocked" | "cancelled") {
            bail!("state phải là done, waiting, blocked hoặc cancelled");
        }
        let waiting_on = if state == "waiting" {
            let w = waiting_on.map(str::trim).unwrap_or("");
            if !matches!(w, "user" | "provider") {
                bail!("state waiting cần waiting_on là user hoặc provider");
            }
            Some(w)
        } else {
            None
        };
        let clean_note = note.map(str::trim).filter(|n| !n.is_empty());

        let woken = {
            let conn = self.conn();
            let tx = conn.unchecked_transaction()?;
            let found: Option<(i64, String, i64)> = tx
                .query_row(
                    "SELECT t.member_id, t.status, p.room_id
                     FROM tasks t JOIN plans p ON p.id = t.plan_id
                     WHERE t.id = ?1",
                    [task_id],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .optional()?;
            let Some((owner_id, current_status, task_room_id)) = found else {
                bail!("không tìm thấy việc #{task_id}");
            };
            if task_room_id != m.room_id {
                bail!("việc #{task_id} không thuộc phòng này");
            }
            if state == "cancelled" {
                if !m.is_master {
                    bail!("chỉ Master mới được huỷ việc");
                }
            } else if owner_id != m.id {
                bail!("chỉ thành viên được giao việc mới được cập nhật trạng thái này");
            }
            if current_status == "cancelled" {
                bail!("việc #{task_id} đã bị huỷ");
            }

            match state {
                "done" => {
                    tx.execute(
                        "UPDATE tasks
                         SET status = 'done', waiting_on = NULL,
                             finished_at = COALESCE(finished_at, unixepoch()),
                             note = COALESCE(?2, note)
                         WHERE id = ?1",
                        params![task_id, clean_note],
                    )?;
                    let in_turn = self
                        .active_turns
                        .lock()
                        .expect("active_turns")
                        .contains_key(&m.id);
                    if in_turn && current_status != "done" {
                        tx.execute(
                            "INSERT OR REPLACE INTO temp.pending_results (task_id, member_id) VALUES (?1, ?2)",
                            params![task_id, m.id],
                        )?;
                    }
                }
                "waiting" => {
                    tx.execute(
                        "UPDATE tasks
                         SET status = 'running', waiting_on = ?2, note = COALESCE(?3, note),
                             result_msg_id = NULL
                         WHERE id = ?1",
                        params![task_id, waiting_on, clean_note],
                    )?;
                }
                "blocked" => {
                    tx.execute(
                        "UPDATE tasks
                         SET status = 'blocked', waiting_on = NULL, note = COALESCE(?2, note),
                             result_msg_id = NULL
                         WHERE id = ?1",
                        params![task_id, clean_note],
                    )?;
                }
                "cancelled" => {
                    tx.execute(
                        "UPDATE tasks
                         SET status = 'cancelled', waiting_on = NULL,
                             finished_at = COALESCE(finished_at, unixepoch()),
                             note = COALESCE(?2, note)
                         WHERE id = ?1",
                        params![task_id, clean_note],
                    )?;
                    cascade_cancel_dependents(&tx, m.room_id, &[task_id])?;
                }
                _ => unreachable!(),
            }
            if state != "done" {
                tx.execute("DELETE FROM temp.pending_results WHERE task_id = ?1", [task_id])?;
            }
            let woken = dispatch_and_report(&tx, m.room_id)?;
            tx.commit()?;
            // Ghi marker sau khi commit nhưng vẫn giữ khoá `conn`: `settle_task_turn` đọc marker
            // cũng dưới `conn` (thứ tự khoá conn -> marker) nên không lọt khoảng giữa hai bước.
            self.task_updated_in_turn
                .lock()
                .expect("task_updated_in_turn")
                .insert(m.id, task_id);
            woken
        };
        if !woken.is_empty() {
            self.wake(&woken);
        }
        Ok(format!("đã cập nhật việc #{task_id}: {state}"))
    }

    /// Đánh dấu bắt đầu một lượt agent: lưu `TurnStart`, xoá cờ `task_updated_in_turn`,
    /// và nếu không phải lượt chỉ đọc báo cáo kế hoạch thì đưa việc mở sang `running`.
    pub(crate) fn begin_task_turn(&self, member_id: i64, turn: &TurnStart) -> Result<()> {
        self.active_turns
            .lock()
            .expect("active_turns")
            .insert(member_id, turn.clone());
        self.task_updated_in_turn
            .lock()
            .expect("task_updated_in_turn")
            .remove(&member_id);
        if let Some(task_id) = turn.task_id {
            self.conn().execute(
                "UPDATE tasks SET status = 'running', waiting_on = NULL
                 WHERE id = ?1 AND member_id = ?2 AND status IN ('queued','running','failed')",
                params![task_id, member_id],
            )?;
        }
        Ok(())
    }

    /// Ghi lại thời gian chạy, số lần gọi công cụ, các bước và 20 công cụ cuối của lượt vào việc đang mở.
    pub(crate) fn record_turn_activity(&self, member_id: i64, turn: &TurnStart) {
        if turn.is_plan_report_only {
            return;
        }
        let Some(snap) = self.snapshot_activity(member_id) else {
            return;
        };
        let conn = self.conn();
        let found: Option<(i64, String)> = conn
            .query_row(
                "SELECT id, tools_json FROM tasks
                 WHERE member_id = ?1 AND status IN ('queued','running','failed')
                 ORDER BY id LIMIT 1",
                [member_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .ok()
            .flatten();
        let Some((task_id, existing_tools_json)) = found else {
            return;
        };
        let mut tools: Vec<DoneTool> =
            serde_json::from_str(&existing_tools_json).unwrap_or_default();
        tools.extend(snap.recent);
        if tools.len() > MAX_RECENT {
            let drop_count = tools.len() - MAX_RECENT;
            tools.drain(..drop_count);
        }
        let tools_json = serde_json::to_string(&tools).unwrap_or_else(|_| "[]".into());
        let elapsed = (snap.elapsed_secs as i64).max(0);
        let tool_count = (snap.total_tools as i64).max(0);
        if !snap.steps.is_empty() {
            let steps_json = serde_json::to_string(&snap.steps).unwrap_or_else(|_| "[]".into());
            let _ = conn.execute(
                "UPDATE tasks
                 SET run_seconds = run_seconds + ?2, tool_count = tool_count + ?3,
                     steps_json = ?4, tools_json = ?5
                 WHERE id = ?1",
                params![task_id, elapsed, tool_count, steps_json, tools_json],
            );
        } else {
            let _ = conn.execute(
                "UPDATE tasks
                 SET run_seconds = run_seconds + ?2, tool_count = tool_count + ?3,
                     tools_json = ?4
                 WHERE id = ?1",
                params![task_id, elapsed, tool_count, tools_json],
            );
        }
    }

    /// Chốt trạng thái việc sau lượt (bị dừng, lỗi, chờ quyền, `hub_task_update`, `ASK`, `BLOCKED`, rỗng hoặc xong),
    /// rồi giao các việc mới đủ điều kiện và báo cáo kế hoạch nếu xong/bị chặn.
    pub(crate) fn settle_task_turn(
        &self,
        member_id: i64,
        started: Instant,
        cancelled: bool,
        turn: &TurnStart,
        reply: Option<(&str, Option<i64>)>,
        error: Option<&str>,
    ) -> Result<()> {
        self.active_turns
            .lock()
            .expect("active_turns")
            .remove(&member_id);
        // Đọc `resumed_at` trước khi giữ `conn` (thứ tự khoá resumed_at -> conn, như
        // `finish_turn_since`). `agent_loop` đã nhả khoá `resumed_at` sau khi ghi xong nên
        // ở đây chỉ cần đọc lại mốc.
        let stopped = cancelled
            || self
                .resumed_at
                .lock()
                .expect("resumed at")
                .get(&member_id)
                .is_some_and(|t| *t >= started);
        let (reply, result_msg_id) = match reply {
            Some((body, id)) => (Some(body), id),
            None => (None, None),
        };

        let mut woken = Vec::new();
        {
            let conn = self.conn();
            // Lấy marker khi đang giữ `conn` (khoá conn -> marker); lấy cả khi thoát sớm bên dưới.
            let updated_task = self
                .task_updated_in_turn
                .lock()
                .expect("task_updated_in_turn")
                .remove(&member_id);
            let member_meta: Option<(i64, String, String, String)> = conn
                .query_row(
                    "SELECT m.room_id, r.flow, m.label, m.status
                     FROM members m JOIN rooms r ON r.id = m.room_id
                     WHERE m.id = ?1",
                    [member_id],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                )
                .optional()?;
            let Some((room_id, flow, member_label, member_status)) = member_meta else {
                return Ok(());
            };
            if flow != "labels" {
                return Ok(());
            }

            let tx = conn.unchecked_transaction()?;
            // Câu trả lời báo xong mới là kết quả. Ghi cùng transaction với việc thả phụ thuộc.
            if !stopped
                && error.is_none()
                && let Some(msg_id) = result_msg_id
                && matches!(decide_task_reply(reply), TaskTurnDecision::Done { .. })
            {
                tx.execute(
                    "UPDATE tasks SET result_msg_id = ?2
                     WHERE member_id = ?1 AND status = 'done'
                       AND id IN (SELECT task_id FROM temp.pending_results WHERE member_id = ?1)",
                    params![member_id, msg_id],
                )?;
            }
            // Câu trả lời cuối đã đăng (hoặc lượt không có): thả việc phụ thuộc, giao ở dưới.
            tx.execute(
                "DELETE FROM temp.pending_results WHERE member_id = ?1",
                [member_id],
            )?;
            if member_status != "removed"
                && let Some(turn_task_id) = turn.task_id
                && let Some((task_id, label_name, title)) = tx
                    .query_row(
                        "SELECT t.id, l.name, t.title
                         FROM tasks t JOIN labels l ON l.id = t.label_id
                         WHERE t.id = ?1 AND t.member_id = ?2 AND t.status IN ('queued','running','failed')",
                        params![turn_task_id, member_id],
                        |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?)),
                    )
                    .optional()?
            {
                // Truy vấn quyền chỉ cần khi quyết định chưa được định bởi dừng/lỗi.
                let has_pending_permission =
                    !stopped && error.is_none() && has_pending_for_member(&tx, member_id)?;
                let decision = decide_task_turn(&TaskTurnInput {
                    stopped,
                    error,
                    has_pending_permission,
                    mcp_updated_this_task: updated_task == Some(task_id),
                    reply,
                });
                match decision {
                    TaskTurnDecision::Requeue => {
                        tx.execute(
                            "UPDATE tasks SET status = 'queued', waiting_on = NULL WHERE id = ?1",
                            [task_id],
                        )?;
                        let has_wake: bool = tx.query_row(
                            "SELECT EXISTS(SELECT 1 FROM inbox WHERE member_id = ?1 AND wake = 1 AND delivered_at IS NULL)",
                            [member_id],
                            |r| r.get(0),
                        )?;
                        if !has_wake {
                            let body = format!(
                                "Tiếp tục việc #{task_id} cho @{member_label} ({label_name}): {title}"
                            );
                            let msg_id = insert_message(
                                &tx,
                                room_id,
                                None,
                                "event",
                                &body,
                                None,
                                "labels",
                                Some(task_id),
                            )?;
                            woken.extend(deliver(&tx, room_id, None, msg_id, |rm| {
                                rm.id == member_id
                            })?);
                        }
                    }
                    TaskTurnDecision::Fail { note } => {
                        tx.execute(
                            "UPDATE tasks SET status = 'failed', waiting_on = NULL, note = ?2 WHERE id = ?1",
                            params![task_id, note],
                        )?;
                    }
                    TaskTurnDecision::KeepRunningPendingPermission => {
                        tx.execute(
                            "UPDATE tasks SET status = 'running', waiting_on = NULL WHERE id = ?1",
                            [task_id],
                        )?;
                    }
                    TaskTurnDecision::KeepMcpUpdate => {
                        // Giữ nguyên trạng thái đã cập nhật qua `hub_task_update`.
                    }
                    TaskTurnDecision::Ask { note } => {
                        // `reply` chắc chắn có khi quyết định là `Ask`.
                        let mentions = text::mentions(reply.unwrap_or_default());
                        let mentions_other_provider =
                            room_members(&tx, room_id)?.into_iter().any(|rm| {
                                rm.id != member_id
                                    && !rm.observer
                                    && rm.role.is_some()
                                    && mentioned(&mentions, &rm)
                            });
                        tx.execute(
                            "UPDATE tasks SET status = 'running', waiting_on = ?2, note = ?3 WHERE id = ?1",
                            params![task_id, ask_waiting_on(mentions_other_provider), note],
                        )?;
                    }
                    TaskTurnDecision::Blocked { note } => {
                        tx.execute(
                            "UPDATE tasks SET status = 'blocked', waiting_on = NULL, note = ?2 WHERE id = ?1",
                            params![task_id, note],
                        )?;
                    }
                    TaskTurnDecision::Done { note } => {
                        tx.execute(
                            "UPDATE tasks
                             SET status = 'done', waiting_on = NULL,
                                 finished_at = COALESCE(finished_at, unixepoch()), note = ?2,
                                 result_msg_id = ?3
                             WHERE id = ?1",
                            params![task_id, note, result_msg_id],
                        )?;
                    }
                }
            }

            let dispatch_woken = dispatch_and_report_for(&tx, room_id, Some(member_id))?;
            for id in dispatch_woken {
                if !woken.contains(&id) {
                    woken.push(id);
                }
            }
            tx.commit()?;
        }
        if !woken.is_empty() {
            self.wake(&woken);
        }
        Ok(())
    }

    /// Khi Hub khởi động: đưa các việc đang `running` của agent Strix mở về `queued`,
    /// và đảm bảo mọi việc `queued` chưa có tin đánh thức trong hộp thư đều có tin gọi lại.
    pub fn reset_interrupted_tasks(&self) -> Result<usize> {
        let (reset_count, woken) = {
            let conn = self.conn();
            let tx = conn.unchecked_transaction()?;
            let reset_count = tx.execute(
                "UPDATE tasks SET status = 'queued', waiting_on = NULL
                 WHERE status = 'running'
                   AND member_id IN (SELECT id FROM members WHERE launched_by_hub = 1 AND status != 'removed')",
                [],
            )?;
            let need_wake: Vec<(i64, i64, i64, String, String, String)> = tx
                .prepare(
                    "SELECT t.id, t.member_id, p.room_id, m.label, l.name, t.title
                     FROM tasks t
                     JOIN plans p ON p.id = t.plan_id
                     JOIN members m ON m.id = t.member_id
                     JOIN labels l ON l.id = t.label_id
                     WHERE t.status = 'queued'
                       AND m.launched_by_hub = 1
                       AND m.status != 'removed'
                       AND NOT EXISTS(
                           SELECT 1 FROM inbox i WHERE i.member_id = m.id AND i.wake = 1 AND i.delivered_at IS NULL
                       )
                     ORDER BY t.id ASC",
                )?
                .query_map([], |r| {
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        r.get(2)?,
                        r.get(3)?,
                        r.get(4)?,
                        r.get(5)?,
                    ))
                })?
                .collect::<Result<_, _>>()?;
            let mut woken = Vec::new();
            // Hub tắt giữa lượt đã đánh `done` thì việc phụ thuộc chưa được giao: giao bây giờ.
            let rooms: Vec<i64> = tx
                .prepare(
                    "SELECT DISTINCT p.room_id FROM plans p JOIN tasks t ON t.plan_id = p.id
                     WHERE t.status = 'todo' OR p.reported_at IS NULL",
                )?
                .query_map([], |r| r.get(0))?
                .collect::<Result<_, _>>()?;
            for rid in rooms {
                woken.extend(dispatch_and_report(&tx, rid)?);
            }
            let mut seen_members: HashSet<i64> = HashSet::new();
            for (tid, mid, rid, mlabel, lname, title) in need_wake {
                if !seen_members.insert(mid) {
                    continue;
                }
                let body = format!("Tiếp tục việc #{tid} cho @{mlabel} ({lname}): {title}");
                let msg_id = insert_message(&tx, rid, None, "event", &body, None, "labels", Some(tid))?;
                for id in deliver(&tx, rid, None, msg_id, |rm| rm.id == mid)? {
                    if !woken.contains(&id) {
                        woken.push(id);
                    }
                }
            }
            tx.commit()?;
            (reset_count, woken)
        };
        if !woken.is_empty() {
            self.wake(&woken);
        }
        Ok(reset_count)
    }

    /// Danh sách kế hoạch và việc của một phòng để hiển thị trên giao diện.
    pub fn room_tasks(&self, code: &str) -> Result<Vec<PlanView>> {
        let conn = self.conn();
        let rid = room_id(&conn, code)?;
        let raw_plans: Vec<(i64, Option<i64>, i64)> = conn
            .prepare("SELECT id, message_id, created_at FROM plans WHERE room_id = ?1 ORDER BY id ASC")?
            .query_map([rid], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect::<Result<_, _>>()?;
        if raw_plans.is_empty() {
            return Ok(Vec::new());
        }

        let mut incomplete_deps: HashMap<i64, Vec<String>> = HashMap::new();
        let mut dep_stmt = conn.prepare(
            "SELECT d.task_id, l.name
             FROM task_deps d
             JOIN tasks t ON t.id = d.task_id
             JOIN plans p ON p.id = t.plan_id
             JOIN tasks dep ON dep.id = d.depends_on
             JOIN labels l ON l.id = dep.label_id
             WHERE p.room_id = ?1
               AND (dep.status != 'done' OR dep.id IN (SELECT task_id FROM temp.pending_results))
             ORDER BY dep.id ASC",
        )?;
        for row in dep_stmt.query_map([rid], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))? {
            let (tid, label) = row?;
            incomplete_deps.entry(tid).or_default().push(label);
        }

        let pending_perm_members: HashSet<i64> = conn
            .prepare(
                "SELECT DISTINCT member_id FROM permission_requests
                 WHERE room_id = ?1 AND status = 'pending' AND created_at >= unixepoch() - ?2",
            )?
            .query_map(params![rid, REQUEST_TTL_SECS], |r| r.get(0))?
            .collect::<Result<_, _>>()?;

        struct RawTask {
            id: i64,
            plan_id: i64,
            member_id: i64,
            provider: String,
            label: String,
            title: String,
            brief: String,
            status: String,
            waiting_on: Option<String>,
            note: Option<String>,
            run_seconds: i64,
            tool_count: i64,
            steps_json: String,
            tools_json: String,
        }
        let raw_tasks: Vec<RawTask> = conn
            .prepare(
                "SELECT t.id, t.plan_id, t.member_id, m.label, l.name, t.title, t.brief,
                        t.status, t.waiting_on, t.note, t.run_seconds, t.tool_count,
                        t.steps_json, t.tools_json
                 FROM tasks t
                 JOIN plans p ON p.id = t.plan_id
                 JOIN members m ON m.id = t.member_id
                 JOIN labels l ON l.id = t.label_id
                 WHERE p.room_id = ?1
                 ORDER BY t.id ASC",
            )?
            .query_map([rid], |r| {
                Ok(RawTask {
                    id: r.get(0)?,
                    plan_id: r.get(1)?,
                    member_id: r.get(2)?,
                    provider: r.get(3)?,
                    label: r.get(4)?,
                    title: r.get(5)?,
                    brief: r.get(6)?,
                    status: r.get(7)?,
                    waiting_on: r.get(8)?,
                    note: r.get(9)?,
                    run_seconds: r.get(10)?,
                    tool_count: r.get(11)?,
                    steps_json: r.get(12)?,
                    tools_json: r.get(13)?,
                })
            })?
            .collect::<Result<_, _>>()?;

        let mut by_plan: HashMap<i64, Vec<TaskView>> = HashMap::new();
        for rt in raw_tasks {
            let (state, waiting_for) = match rt.status.as_str() {
                "todo" => match incomplete_deps.get(&rt.id) {
                    Some(labels) if !labels.is_empty() => {
                        ("waiting_dep".to_string(), Some(labels.join(", ")))
                    }
                    _ => ("todo".to_string(), None),
                },
                "running" => {
                    if pending_perm_members.contains(&rt.member_id)
                        || rt.waiting_on.as_deref() == Some("user")
                    {
                        ("needs_user".to_string(), None)
                    } else if rt.waiting_on.as_deref() == Some("provider") {
                        let target = find_target_provider(
                            &conn,
                            rid,
                            rt.id,
                            rt.member_id,
                            rt.note.as_deref(),
                        )?;
                        ("waiting_provider".to_string(), target)
                    } else {
                        ("running".to_string(), None)
                    }
                }
                other => (other.to_string(), None),
            };
            let steps: Vec<Step> = serde_json::from_str(&rt.steps_json).unwrap_or_default();
            let tools: Vec<DoneTool> = serde_json::from_str(&rt.tools_json).unwrap_or_default();
            by_plan.entry(rt.plan_id).or_default().push(TaskView {
                id: rt.id,
                member_id: rt.member_id,
                provider: rt.provider,
                label: rt.label,
                title: rt.title,
                brief: rt.brief,
                state,
                waiting_for,
                note: rt.note,
                run_seconds: rt.run_seconds,
                tool_count: rt.tool_count,
                steps,
                tools,
            });
        }

        Ok(raw_plans
            .into_iter()
            .map(|(id, message_id, created_at)| PlanView {
                id,
                message_id,
                created_at,
                tasks: by_plan.remove(&id).unwrap_or_default(),
            })
            .collect())
    }

    /// Thao tác của người dùng trên một việc: `retry`, `cancel` hoặc `done`.
    pub fn task_action(&self, task_id: i64, action: &str) -> Result<()> {
        if !matches!(action, "retry" | "cancel" | "done") {
            bail!("hành động phải là retry, cancel hoặc done");
        }
        let woken = {
            let conn = self.conn();
            let tx = conn.unchecked_transaction()?;
            let found: Option<(i64, i64, i64, String, String, String, String)> = tx
                .query_row(
                    "SELECT t.plan_id, t.member_id, p.room_id, t.status, m.label, m.status, l.name
                     FROM tasks t
                     JOIN plans p ON p.id = t.plan_id
                     JOIN members m ON m.id = t.member_id
                     JOIN labels l ON l.id = t.label_id
                     WHERE t.id = ?1",
                    [task_id],
                    |r| {
                        Ok((
                            r.get(0)?,
                            r.get(1)?,
                            r.get(2)?,
                            r.get(3)?,
                            r.get(4)?,
                            r.get(5)?,
                            r.get(6)?,
                        ))
                    },
                )
                .optional()?;
            let Some((plan_id, member_id, room_id, status, m_label, m_status, label_name)) = found
            else {
                bail!("không tìm thấy việc #{task_id}");
            };
            let title: String =
                tx.query_row("SELECT title FROM tasks WHERE id = ?1", [task_id], |r| r.get(0))?;

            let woken = match action {
                "retry" => {
                    if !matches!(status.as_str(), "failed" | "blocked") {
                        bail!("chỉ thử lại được việc đang failed hoặc blocked");
                    }
                    if m_status == "removed" {
                        bail!("{m_label} đã rời phòng");
                    }
                    tx.execute(
                        "UPDATE tasks
                         SET status = 'queued', note = NULL, waiting_on = NULL, finished_at = NULL
                         WHERE id = ?1",
                        [task_id],
                    )?;
                    tx.execute("UPDATE plans SET reported_at = NULL WHERE id = ?1", [plan_id])?;
                    let body = format!(
                        "Thử lại việc #{task_id} cho @{m_label} ({label_name}): {title}"
                    );
                    let msg_id = insert_message(
                        &tx,
                        room_id,
                        None,
                        "event",
                        &body,
                        None,
                        "labels",
                        Some(task_id),
                    )?;
                    deliver(&tx, room_id, None, msg_id, |rm| rm.id == member_id)?
                }
                "cancel" => {
                    if matches!(status.as_str(), "done" | "cancelled") {
                        bail!("việc #{task_id} đã ở trạng thái {status}");
                    }
                    tx.execute(
                        "UPDATE tasks
                         SET status = 'cancelled', waiting_on = NULL,
                             finished_at = COALESCE(finished_at, unixepoch())
                         WHERE id = ?1",
                        [task_id],
                    )?;
                    cascade_cancel_dependents(&tx, room_id, &[task_id])?;
                    dispatch_and_report(&tx, room_id)?
                }
                "done" => {
                    if status == "cancelled" {
                        bail!("việc #{task_id} đã bị huỷ");
                    }
                    tx.execute(
                        "UPDATE tasks
                         SET status = 'done', waiting_on = NULL,
                             finished_at = COALESCE(finished_at, unixepoch())
                         WHERE id = ?1",
                        [task_id],
                    )?;
                    dispatch_and_report(&tx, room_id)?
                }
                _ => unreachable!(),
            };
            tx.commit()?;
            woken
        };
        if !woken.is_empty() {
            self.wake(&woken);
        }
        Ok(())
    }
}

/// Test: giao việc ngay như khi lượt của Master (agent do Strix mở) kết thúc.
#[cfg(test)]
impl Hub {
    pub(crate) fn dispatch_for_test(&self, code: &str) {
        let room_id = self.room_info(code).unwrap().id;
        dispatch_and_report(&self.conn(), room_id).unwrap();
    }
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use super::*;
    use crate::{
        db,
        hub::NewRoomProvider,
    };

    fn hub() -> Hub {
        Hub::new(db::open_in_memory().unwrap(), "http://127.0.0.1:7777")
    }

    /// Đầu vào mặc định: không dừng, không lỗi, không chờ quyền, không cập nhật MCP, có câu trả lời.
    fn input<'a>(reply: Option<&'a str>) -> TaskTurnInput<'a> {
        TaskTurnInput {
            stopped: false,
            error: None,
            has_pending_permission: false,
            mcp_updated_this_task: false,
            reply,
        }
    }

    #[test]
    fn decide_stopped_beats_everything() {
        let i = TaskTurnInput {
            stopped: true,
            error: Some("hỏng"),
            has_pending_permission: true,
            mcp_updated_this_task: true,
            ..input(Some("DONE"))
        };
        assert_eq!(decide_task_turn(&i), TaskTurnDecision::Requeue);
    }

    #[test]
    fn decide_error_beats_pending_mcp_and_reply() {
        let i = TaskTurnInput {
            error: Some("quá giờ\nchi tiết"),
            has_pending_permission: true,
            mcp_updated_this_task: true,
            ..input(Some("DONE"))
        };
        assert_eq!(
            decide_task_turn(&i),
            TaskTurnDecision::Fail {
                note: "quá giờ chi tiết".into()
            }
        );
        // Lỗi không có chữ nào: ghi chú mặc định.
        let blank = TaskTurnInput {
            error: Some("  "),
            ..input(None)
        };
        assert_eq!(
            decide_task_turn(&blank),
            TaskTurnDecision::Fail {
                note: "Lượt chạy thất bại".into()
            }
        );
    }

    #[test]
    fn decide_pending_permission_beats_mcp_update_and_reply() {
        let i = TaskTurnInput {
            has_pending_permission: true,
            mcp_updated_this_task: true,
            ..input(Some("DONE"))
        };
        assert_eq!(
            decide_task_turn(&i),
            TaskTurnDecision::KeepRunningPendingPermission
        );
    }

    #[test]
    fn decide_mcp_update_beats_reply() {
        for reply in [
            Some("DONE nhầm"),
            Some("ASK gì?"),
            Some("BLOCKED"),
            Some(" "),
            None,
        ] {
            let i = TaskTurnInput {
                mcp_updated_this_task: true,
                ..input(reply)
            };
            assert_eq!(decide_task_turn(&i), TaskTurnDecision::KeepMcpUpdate);
        }
    }

    #[test]
    fn decide_reply_branches() {
        assert_eq!(
            decide_task_turn(&input(Some("ASK dùng màu gì?"))),
            TaskTurnDecision::Ask {
                note: Some("ASK dùng màu gì?".into())
            }
        );
        assert_eq!(
            decide_task_turn(&input(Some("**BLOCKED** thiếu API"))),
            TaskTurnDecision::Blocked {
                note: Some("**BLOCKED** thiếu API".into())
            }
        );
        assert_eq!(
            decide_task_turn(&input(Some("DONE hoàn tất"))),
            TaskTurnDecision::Done {
                note: Some("DONE hoàn tất".into())
            }
        );
        // Từ khoá chỉ tính khi đứng riêng: "ASKING" là câu trả lời thường.
        assert!(matches!(
            decide_task_turn(&input(Some("ASKING lại sau"))),
            TaskTurnDecision::Done { .. }
        ));
        // Rỗng hoặc toàn khoảng trắng hoặc không có câu trả lời -> failed.
        let empty = TaskTurnDecision::Fail {
            note: "Phản hồi rỗng".into(),
        };
        assert_eq!(decide_task_turn(&input(None)), empty);
        assert_eq!(decide_task_turn(&input(Some(""))), empty);
        assert_eq!(decide_task_turn(&input(Some("  \n "))), empty);
    }

    #[test]
    fn ask_waiting_on_follows_mentions() {
        assert_eq!(ask_waiting_on(true), "provider");
        assert_eq!(ask_waiting_on(false), "user");
    }

    fn label_id(h: &Hub, name: &str) -> i64 {
        h.list_labels()
            .unwrap()
            .into_iter()
            .find(|l| l.name == name)
            .unwrap()
            .id
    }

    fn member_key(h: &Hub, id: i64) -> String {
        h.conn()
            .query_row("SELECT session_key FROM members WHERE id = ?1", [id], |r| r.get(0))
            .unwrap()
    }

    fn setup_room(h: &Hub) -> (String, i64, String, i64, String) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().to_string_lossy().into_owned();
        // Giữ đường dẫn tồn tại trong DB: thư mục tạm chỉ cần để tạo phòng.
        let room = h
            .create_labels_room(
                &path,
                &[
                    NewRoomProvider {
                        provider: "claude".into(),
                        master: true,
                        label_ids: vec![label_id(h, "Planning"), label_id(h, "Code"), label_id(h, "Testing")],
                        model: None,
                        effort: None,
                    },
                    NewRoomProvider {
                        provider: "antigravity".into(),
                        master: false,
                        label_ids: vec![label_id(h, "Design"), label_id(h, "Design review")],
                        model: None,
                        effort: None,
                    },
                ],
            )
            .unwrap();
        let ms = h.members(&room.code).unwrap();
        let claude = ms.iter().find(|m| m.label == "Claude").unwrap().id;
        let agy = ms.iter().find(|m| m.label == "Antigravity").unwrap().id;
        let ck = member_key(h, claude);
        let ak = member_key(h, agy);
        h.read(&ck).unwrap();
        h.read(&ak).unwrap();
        (room.code, claude, ck, agy, ak)
    }

    fn spec(ref_id: Option<&str>, label: &str, title: &str, after: Option<Vec<&str>>) -> TaskSpec {
        TaskSpec {
            ref_id: ref_id.map(str::to_string),
            label: label.to_string(),
            provider: None,
            title: title.to_string(),
            brief: Some(format!("Chi tiết {title}")),
            after: after.map(|a| a.into_iter().map(str::to_string).collect()),
        }
    }

    #[test]
    fn sequential_dependency_chain_runs_and_reports_master_once() {
        let h = hub();
        let (code, claude, ck, agy, ak) = setup_room(&h);
        // Không phải Master không được tạo việc.
        assert!(
            h.create_tasks(&ak, &[spec(None, "Design", "x", None)])
                .unwrap_err()
                .to_string()
                .contains("chỉ Master mới được tạo việc")
        );

        // Master nhận tin người dùng và tạo chuỗi 3 việc: Design (Agy) -> Code (Claude) -> Design review (Agy).
        h.post_user(&code, "Làm lại trang đăng nhập").unwrap();
        let m_turn = h.turn_start(claude).unwrap();
        h.begin_task_turn(claude, &m_turn).unwrap();
        h.read(&ck).unwrap();

        let created = h
            .create_tasks(
                &ck,
                &[
                    spec(Some("ui"), "Design", "Vẽ Login", None),
                    spec(Some("code"), "Code", "Code Login", Some(vec!["ui"])),
                    spec(Some("rev"), "Design review", "Soát Login", Some(vec!["code"])),
                ],
            )
            .unwrap();
        assert!(created.contains("(ui)") && created.contains("(code)") && created.contains("(rev)"), "{created}");
        // Master là agent Strix mở nên chưa giao việc trước khi kết thúc lượt.
        let plans = h.room_tasks(&code).unwrap();
        assert_eq!(plans[0].tasks.iter().map(|t| t.state.as_str()).collect::<Vec<_>>(), ["todo", "waiting_dep", "waiting_dep"]);
        assert_eq!(plans[0].tasks[1].waiting_for.as_deref(), Some("Design"));

        let master_msg = h
            .post_turn_reply(claude, &m_turn, "Mình đã chia 3 việc.")
            .unwrap()
            .unwrap();
        h.settle_task_turn(claude, Instant::now(), false, &m_turn, Some(("Mình đã chia 3 việc.", None)), None)
            .unwrap();

        // Tin Master có task_id = None và plans.message_id gắn đúng tin đó.
        let msgs = h.messages(&code, 0).unwrap();
        let m_view = msgs.iter().find(|m| m.id == master_msg).unwrap();
        assert_eq!(m_view.task_id, None);
        let plans = h.room_tasks(&code).unwrap();
        assert_eq!(plans[0].message_id, Some(master_msg));
        assert_eq!(plans[0].tasks[0].state, "queued");
        assert!(!h.has_wake(claude).unwrap());
        assert!(h.has_wake(agy).unwrap());

        // Việc 1: Antigravity làm Design, đính kèm file rồi trả lời -> giao việc 2 cho Claude, Master chưa thức.
        let t1_turn = h.turn_start(agy).unwrap();
        assert!(!t1_turn.woken_by_user);
        h.begin_task_turn(agy, &t1_turn).unwrap();
        let brief1 = h.read(&ak).unwrap();
        assert!(brief1.contains("## Việc của bạn") && brief1.contains("#1 (Design): Vẽ Login"), "{brief1}");
        h.post_turn_reply(agy, &t1_turn, "DONE vẽ xong .strix/canvas/login/Main.html").unwrap();
        h.settle_task_turn(
            agy,
            Instant::now(),
            false,
            &t1_turn,
            Some(("DONE vẽ xong .strix/canvas/login/Main.html", None)),
            None,
        )
        .unwrap();
        assert!(!h.has_wake(agy).unwrap());
        assert!(h.has_wake(claude).unwrap());

        // Việc 2: Claude làm Code; briefing phải có phụ thuộc #1 + note.
        let t2_turn = h.turn_start(claude).unwrap();
        h.begin_task_turn(claude, &t2_turn).unwrap();
        let brief2 = h.read(&ck).unwrap();
        assert!(brief2.contains("## Việc của bạn") && brief2.contains("#2 (Code): Code Login"), "{brief2}");
        assert!(brief2.contains("- Phụ thuộc #1 (Design): Vẽ Login"), "{brief2}");
        assert!(brief2.contains("DONE vẽ xong"), "{brief2}");
        h.post_turn_reply(claude, &t2_turn, "DONE đã code xong").unwrap();
        h.settle_task_turn(claude, Instant::now(), false, &t2_turn, Some(("DONE đã code xong", None)), None)
            .unwrap();
        assert!(h.has_wake(agy).unwrap());
        assert!(!h.has_wake(claude).unwrap());

        // Việc 3: Antigravity soát xong -> kế hoạch hoàn tất, reported_at được đặt và chỉ Master thức một lần.
        let t3_turn = h.turn_start(agy).unwrap();
        h.begin_task_turn(agy, &t3_turn).unwrap();
        h.read(&ak).unwrap();
        h.post_turn_reply(agy, &t3_turn, "DONE đạt yêu cầu").unwrap();
        h.settle_task_turn(agy, Instant::now(), false, &t3_turn, Some(("DONE đạt yêu cầu", None)), None)
            .unwrap();
        assert!(h.has_wake(claude).unwrap());
        assert!(!h.has_wake(agy).unwrap());
        let reported: Option<i64> = h
            .conn()
            .query_row("SELECT reported_at FROM plans WHERE id = 1", [], |r| r.get(0))
            .unwrap();
        assert!(reported.is_some());
        let report_msgs: Vec<_> = h
            .messages(&code, 0)
            .unwrap()
            .into_iter()
            .filter(|m| m.body.starts_with(PLAN_REPORT_PREFIX))
            .collect();
        assert_eq!(report_msgs.len(), 1);
        assert_eq!(report_msgs[0].task_id, None);
    }

    #[test]
    fn rejects_cycles_duplicate_refs_and_missing_labels() {
        let h = hub();
        let (code, _, ck, _, _) = setup_room(&h);

        let err_cycle = h
            .create_tasks(
                &ck,
                &[
                    spec(Some("a"), "Code", "A", Some(vec!["b"])),
                    spec(Some("b"), "Design", "B", Some(vec!["a"])),
                ],
            )
            .unwrap_err()
            .to_string();
        assert!(err_cycle.contains("vòng"), "{err_cycle}");

        let err_dup = h
            .create_tasks(
                &ck,
                &[
                    spec(Some("a"), "Code", "A", None),
                    spec(Some("a"), "Design", "B", None),
                ],
            )
            .unwrap_err()
            .to_string();
        assert!(err_dup.contains("trùng"), "{err_dup}");

        let err_label = h
            .create_tasks(&ck, &[spec(None, "Code review", "Review", None)])
            .unwrap_err()
            .to_string();
        assert!(err_label.contains("ASK"), "{err_label}");
        assert!(h.room_tasks(&code).unwrap().is_empty());
    }

    fn count_rows(h: &Hub, table: &str) -> i64 {
        h.conn()
            .query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0))
            .unwrap()
    }

    /// Số dòng plans/tasks/task_deps, để so sánh trước và sau một lệnh bị từ chối.
    fn db_counts(h: &Hub) -> (i64, i64, i64) {
        (
            count_rows(h, "plans"),
            count_rows(h, "tasks"),
            count_rows(h, "task_deps"),
        )
    }

    fn err_of(h: &Hub, key: &str, specs: &[TaskSpec]) -> String {
        h.create_tasks(key, specs).unwrap_err().to_string()
    }

    #[test]
    fn rejects_cross_room_cancelled_self_and_unknown_dependencies() {
        let h = hub();
        let (_, claude, ck, agy, _) = setup_room(&h);
        // Phòng thứ hai có một việc #1; phòng thứ nhất chưa có việc nào.
        let (_, _, ck2, _, _) = setup_room(&h);
        h.create_tasks(&ck2, &[spec(None, "Design", "Việc phòng khác", None)])
            .unwrap();
        let before = db_counts(&h);

        // Phụ thuộc việc của phòng khác -> "không tìm thấy" (cả dạng #N và N).
        for item in ["#1", "1"] {
            let e = err_of(&h, &ck, &[spec(None, "Code", "A", Some(vec![item]))]);
            assert!(e.contains("không tìm thấy việc phụ thuộc") && e.contains(item), "{e}");
        }
        // ID không tồn tại và chuỗi không phải số cũng cùng lỗi.
        for item in ["#999", "abc"] {
            let e = err_of(&h, &ck, &[spec(None, "Code", "A", Some(vec![item]))]);
            assert!(e.contains("không tìm thấy việc phụ thuộc"), "{e}");
        }
        // Việc tự phụ thuộc chính nó (qua ref).
        let e = err_of(&h, &ck, &[spec(Some("a"), "Code", "Tự lặp", Some(vec!["a"]))]);
        assert!(e.contains("không thể phụ thuộc chính nó") && e.contains("Tự lặp"), "{e}");
        assert_eq!(db_counts(&h), before);
        assert!(!h.has_wake(claude).unwrap() && !h.has_wake(agy).unwrap());

        // Phụ thuộc việc đã huỷ bị từ chối, việc chưa huỷ thì được.
        h.create_tasks(
            &ck,
            &[
                spec(None, "Design", "Sẽ huỷ", None),
                spec(None, "Code", "Giữ lại", None),
            ],
        )
        .unwrap();
        let tasks_of_room: Vec<i64> = h
            .conn()
            .prepare(
                "SELECT t.id FROM tasks t JOIN plans p ON p.id = t.plan_id
                 WHERE p.room_id = (SELECT room_id FROM members WHERE id = ?1) ORDER BY t.id",
            )
            .unwrap()
            .query_map([claude], |r| r.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        let (cancelled, kept) = (tasks_of_room[0], tasks_of_room[1]);
        h.update_task(&ck, cancelled, "cancelled", None, None).unwrap();
        let before = db_counts(&h);
        let item = format!("#{cancelled}");
        let e = err_of(&h, &ck, &[spec(None, "Code", "B", Some(vec![item.as_str()]))]);
        assert!(e.contains("đã bị huỷ") && e.contains(&item), "{e}");
        assert_eq!(db_counts(&h), before);
        h.create_tasks(&ck, &[spec(None, "Code", "C", Some(vec![format!("#{kept}").as_str()]))])
            .unwrap();
    }

    #[test]
    fn batch_ref_beats_existing_task_id() {
        let h = hub();
        let (_, _, ck, _, _) = setup_room(&h);
        // Tạo sẵn việc #1..#3.
        h.create_tasks(
            &ck,
            &[
                spec(None, "Design", "Cũ 1", None),
                spec(None, "Design", "Cũ 2", None),
                spec(None, "Design", "Cũ 3", None),
            ],
        )
        .unwrap();
        // Batch có ref "3" (việc #4) và việc #5 phụ thuộc "3": phải trỏ #4 chứ không phải #3 có sẵn.
        // Việc #6 phụ thuộc "#3" -> trỏ việc có sẵn (ref chỉ khớp đúng chuỗi "3").
        h.create_tasks(
            &ck,
            &[
                spec(Some("3"), "Design", "Ref ba", None),
                spec(None, "Code", "Theo ref", Some(vec!["3"])),
                spec(None, "Code", "Theo id", Some(vec!["#3"])),
            ],
        )
        .unwrap();
        let deps: Vec<(i64, i64)> = h
            .conn()
            .prepare("SELECT task_id, depends_on FROM task_deps ORDER BY task_id")
            .unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(deps, [(5, 4), (6, 3)]);
    }

    #[test]
    fn duplicate_after_entries_and_repeated_existing_id_insert_one_edge() {
        let h = hub();
        let (_, _, ck, _, _) = setup_room(&h);
        h.create_tasks(&ck, &[spec(None, "Design", "Cũ", None)]).unwrap();
        h.create_tasks(
            &ck,
            &[
                spec(Some("a"), "Design", "A", None),
                spec(None, "Code", "B", Some(vec!["a", " a ", "#1", "1", ""])),
            ],
        )
        .unwrap();
        assert_eq!(count_rows(&h, "task_deps"), 2);
    }

    #[test]
    fn failed_validation_leaves_db_untouched() {
        let h = hub();
        let (_, claude, ck, agy, _) = setup_room(&h);
        h.create_tasks(&ck, &[spec(None, "Design", "Có sẵn", None)]).unwrap();
        let before = db_counts(&h);
        // Chu trình ở việc thứ hai và thứ ba, việc đầu hợp lệ: không được ghi dở việc đầu.
        let e = err_of(
            &h,
            &ck,
            &[
                spec(None, "Design", "Ổn", None),
                spec(Some("a"), "Code", "A", Some(vec!["b"])),
                spec(Some("b"), "Design", "B", Some(vec!["a"])),
            ],
        );
        assert!(e.contains("vòng"), "{e}");
        assert_eq!(db_counts(&h), before);
        assert!(!h.has_wake(claude).unwrap() && !h.has_wake(agy).unwrap());
    }

    #[test]
    fn insert_failure_rolls_back_plan_and_tasks() {
        let h = hub();
        let (_, claude, ck, agy, _) = setup_room(&h);
        h.create_tasks(&ck, &[spec(None, "Design", "Có sẵn", None)]).unwrap();
        let before = db_counts(&h);
        h.conn()
            .execute_batch(
                "CREATE TRIGGER fail_dep BEFORE INSERT ON task_deps
                 BEGIN SELECT RAISE(ABORT, 'x'); END;",
            )
            .unwrap();
        let e = err_of(
            &h,
            &ck,
            &[
                spec(Some("a"), "Design", "A", None),
                spec(None, "Code", "B", Some(vec!["a"])),
            ],
        );
        assert!(e.contains('x'), "{e}");
        // Plan và các việc đã chèn trước khi lỗi phải được hoàn tác.
        assert_eq!(db_counts(&h), before);
        assert!(!h.has_wake(claude).unwrap() && !h.has_wake(agy).unwrap());

        // Gỡ trigger thì cùng đợt tạo được bình thường: khóa và kết nối vẫn dùng được.
        h.conn().execute_batch("DROP TRIGGER fail_dep").unwrap();
        h.create_tasks(
            &ck,
            &[
                spec(Some("a"), "Design", "A", None),
                spec(None, "Code", "B", Some(vec!["a"])),
            ],
        )
        .unwrap();
        assert_eq!(count_rows(&h, "plans"), before.0 + 1);
    }

    #[test]
    fn cascade_cancel_and_member_remove_and_label_loss() {
        let h = hub();
        let (code, claude, ck, agy, _) = setup_room(&h);
        h.create_tasks(
            &ck,
            &[
                spec(Some("t1"), "Design", "UI", None),
                spec(Some("t2"), "Code", "Code", Some(vec!["t1"])),
                spec(Some("t3"), "Testing", "Test", Some(vec!["t2"])),
            ],
        )
        .unwrap();
        // Huỷ t1 -> t2 và t3 bị huỷ dây chuyền, kế hoạch báo hoàn tất.
        h.update_task(&ck, 1, "cancelled", None, Some("bỏ")).unwrap();
        let tasks = &h.room_tasks(&code).unwrap()[0].tasks;
        assert_eq!(tasks[0].state, "cancelled");
        assert_eq!(tasks[1].state, "cancelled");
        assert_eq!(tasks[2].state, "cancelled");
        h.read(&ck).unwrap();

        // Tạo kế hoạch 2: mất nhãn Design -> việc todo bị blocked, Master được báo.
        h.create_tasks(
            &ck,
            &[
                spec(Some("a1"), "Code", "Bước 1", None),
                spec(Some("a2"), "Design", "Bước 2", Some(vec!["a1"])),
            ],
        )
        .unwrap();
        h.read(&ck).unwrap();
        h.update_member_labels(agy, &[label_id(&h, "Design review")], None, None).unwrap();
        let plan2 = &h.room_tasks(&code).unwrap()[1].tasks;
        assert_eq!(plan2[1].state, "blocked");
        assert_eq!(plan2[1].note.as_deref(), Some("Thành viên không còn nhãn này"));
        assert!(h.has_wake(claude).unwrap());

        // Gỡ thành viên còn việc mở -> việc mở bị huỷ và các việc phụ thuộc huỷ dây chuyền.
        h.update_member_labels(agy, &[label_id(&h, "Design")], None, None).unwrap();
        h.read(&ck).unwrap();
        h.create_tasks(
            &ck,
            &[
                spec(Some("b1"), "Design", "Mới 1", None),
                spec(Some("b2"), "Code", "Mới 2", Some(vec!["b1"])),
            ],
        )
        .unwrap();
        h.read(&ck).unwrap();
        h.remove_member(agy).unwrap();
        let plan3 = &h.room_tasks(&code).unwrap()[2].tasks;
        assert_eq!(plan3[0].state, "cancelled");
        assert_eq!(plan3[1].state, "cancelled");
        assert!(h.has_wake(claude).unwrap());
    }

    #[test]
    fn turn_status_table_covers_every_outcome() {
        let h = hub();
        let (code, _claude, ck, agy, ak) = setup_room(&h);
        h.create_tasks(&ck, &[spec(None, "Design", "Việc 1", None)]).unwrap();
        h.dispatch_for_test(&code);
        h.read(&ak).unwrap();

        // 1. plan-report-only không đụng việc đang mở.
        let rid = h.room_info(&code).unwrap().id;
        let fake_report = insert_message(&h.conn(), rid, None, "event", "Kế hoạch #99 đã xong: ok", None, "labels", None).unwrap();
        h.conn()
            .execute("INSERT INTO inbox(member_id, message_id, wake) VALUES (?1, ?2, 1)", params![agy, fake_report])
            .unwrap();
        let report_turn = h.turn_start(agy).unwrap();
        assert!(report_turn.is_plan_report_only);
        h.begin_task_turn(agy, &report_turn).unwrap();
        assert_eq!(h.room_tasks(&code).unwrap()[0].tasks[0].state, "queued");
        h.settle_task_turn(agy, Instant::now(), false, &report_turn, Some(("ok", None)), None).unwrap();
        assert_eq!(h.room_tasks(&code).unwrap()[0].tasks[0].state, "queued");
        h.read(&ak).unwrap();

        // 2. stopped (cancelled) -> quay về queued và có tin wake.
        let t = h.turn_start(agy).unwrap();
        h.begin_task_turn(agy, &t).unwrap();
        assert_eq!(h.room_tasks(&code).unwrap()[0].tasks[0].state, "running");
        h.settle_task_turn(agy, Instant::now(), true, &t, None, None).unwrap();
        assert_eq!(h.room_tasks(&code).unwrap()[0].tasks[0].state, "queued");
        assert!(h.has_wake(agy).unwrap());

        // 3. error -> failed.
        let t = h.turn_start(agy).unwrap();
        h.begin_task_turn(agy, &t).unwrap();
        h.read(&ak).unwrap();
        h.settle_task_turn(agy, Instant::now(), false, &t, None, Some("quá giờ")).unwrap();
        let view = &h.room_tasks(&code).unwrap()[0].tasks[0];
        assert_eq!(view.state, "failed");
        assert_eq!(view.note.as_deref(), Some("quá giờ"));

        // 4. pending permission -> running / needs_user.
        h.task_action(1, "retry").unwrap();
        let t = h.turn_start(agy).unwrap();
        h.begin_task_turn(agy, &t).unwrap();
        h.read(&ak).unwrap();
        h.request_permission(&ak, "Bash", "npm test", None).unwrap();
        h.settle_task_turn(agy, Instant::now(), false, &t, Some(("chờ duyệt", None)), None).unwrap();
        let view = &h.room_tasks(&code).unwrap()[0].tasks[0];
        assert_eq!(view.state, "needs_user");
        h.conn().execute("UPDATE permission_requests SET status = 'denied'", []).unwrap();

        // 5. ASK không @ -> running + needs_user (waiting_on = user).
        let t = h.turn_start(agy).unwrap();
        h.begin_task_turn(agy, &t).unwrap();
        h.settle_task_turn(agy, Instant::now(), false, &t, Some(("ASK dùng màu gì?", None)), None).unwrap();
        assert_eq!(h.room_tasks(&code).unwrap()[0].tasks[0].state, "needs_user");

        // 6. ASK @Claude -> running + waiting_provider (waiting_for = Claude).
        let t = h.turn_start(agy).unwrap();
        h.begin_task_turn(agy, &t).unwrap();
        h.settle_task_turn(agy, Instant::now(), false, &t, Some(("ASK @Claude API gì?", None)), None).unwrap();
        let view = &h.room_tasks(&code).unwrap()[0].tasks[0];
        assert_eq!(view.state, "waiting_provider");
        assert_eq!(view.waiting_for.as_deref(), Some("Claude"));

        // 7. hub_task_update được tôn trọng khi kết thúc lượt.
        let t = h.turn_start(agy).unwrap();
        h.begin_task_turn(agy, &t).unwrap();
        h.update_task(&ak, 1, "blocked", None, Some("thiếu tài liệu")).unwrap();
        h.settle_task_turn(agy, Instant::now(), false, &t, Some(("DONE nhầm", None)), None).unwrap();
        let view = &h.room_tasks(&code).unwrap()[0].tasks[0];
        assert_eq!(view.state, "blocked");
        assert_eq!(view.note.as_deref(), Some("thiếu tài liệu"));

        // 8. BLOCKED từ câu trả lời -> blocked.
        h.task_action(1, "retry").unwrap();
        let t = h.turn_start(agy).unwrap();
        h.begin_task_turn(agy, &t).unwrap();
        h.read(&ak).unwrap();
        h.settle_task_turn(agy, Instant::now(), false, &t, Some(("BLOCKED thiếu API", None)), None).unwrap();
        assert_eq!(h.room_tasks(&code).unwrap()[0].tasks[0].state, "blocked");

        // 9. Phản hồi rỗng -> failed.
        h.task_action(1, "retry").unwrap();
        let t = h.turn_start(agy).unwrap();
        h.begin_task_turn(agy, &t).unwrap();
        h.read(&ak).unwrap();
        h.settle_task_turn(agy, Instant::now(), false, &t, Some(("   ", None)), None).unwrap();
        let view = &h.room_tasks(&code).unwrap()[0].tasks[0];
        assert_eq!(view.state, "failed");
        assert_eq!(view.note.as_deref(), Some("Phản hồi rỗng"));

        // 10. Phản hồi bình thường -> done.
        let t = h.turn_start(agy).unwrap();
        h.begin_task_turn(agy, &t).unwrap();
        h.settle_task_turn(agy, Instant::now(), false, &t, Some(("DONE hoàn tất", None)), None).unwrap();
        assert_eq!(h.room_tasks(&code).unwrap()[0].tasks[0].state, "done");
    }

    fn task_status(h: &Hub, id: i64) -> String {
        h.conn()
            .query_row("SELECT status FROM tasks WHERE id = ?1", [id], |r| r.get(0))
            .unwrap()
    }

    #[test]
    fn settle_skips_removed_member_but_still_dispatches_and_consumes_marker() {
        let h = hub();
        let (code, claude, ck, agy, ak) = setup_room(&h);
        h.create_tasks(&ck, &[spec(None, "Design", "Việc A", None)])
            .unwrap();
        h.dispatch_for_test(&code);
        // Việc B của Claude chưa được giao (todo) cho tới khi có lần giao việc kế tiếp.
        h.create_tasks(&ck, &[spec(None, "Code", "Việc B", None)])
            .unwrap();
        h.read(&ak).unwrap();
        let t = h.turn_start(agy).unwrap();
        h.begin_task_turn(agy, &t).unwrap();
        assert_eq!(task_status(&h, 1), "running");
        assert_eq!(task_status(&h, 2), "todo");

        // Thành viên bị đánh dấu removed khi lượt kết thúc: việc của họ giữ nguyên.
        h.conn()
            .execute("UPDATE members SET status = 'removed' WHERE id = ?1", [agy])
            .unwrap();
        h.task_updated_in_turn.lock().unwrap().insert(agy, 1);
        h.settle_task_turn(agy, Instant::now(), false, &t, Some(("DONE xong", None)), None)
            .unwrap();
        assert_eq!(task_status(&h, 1), "running");
        // ... nhưng Hub vẫn giao việc kế tiếp cho thành viên khác và đánh thức họ.
        assert_eq!(task_status(&h, 2), "queued");
        assert!(h.has_wake(claude).unwrap());
        // Marker bị tiêu thụ kể cả khi bỏ qua cập nhật.
        assert!(h.task_updated_in_turn.lock().unwrap().get(&agy).is_none());
    }

    #[test]
    fn settle_ignores_permission_request_older_than_ttl() {
        let h = hub();
        let (code, _claude, ck, agy, ak) = setup_room(&h);
        h.create_tasks(&ck, &[spec(None, "Design", "Việc 1", None)])
            .unwrap();
        h.dispatch_for_test(&code);
        let t = h.turn_start(agy).unwrap();
        h.begin_task_turn(agy, &t).unwrap();
        h.read(&ak).unwrap();
        h.request_permission(&ak, "Bash", "npm test", None).unwrap();
        assert!(has_pending_for_member(&h.conn(), agy).unwrap());
        // Quá hạn 24 giờ: không còn tính là đang chờ, lượt xử lý như câu trả lời thường.
        h.conn()
            .execute(
                "UPDATE permission_requests SET created_at = unixepoch() - ?1",
                [REQUEST_TTL_SECS + 10],
            )
            .unwrap();
        assert!(!has_pending_for_member(&h.conn(), agy).unwrap());
        h.settle_task_turn(agy, Instant::now(), false, &t, Some(("DONE hoàn tất", None)), None)
            .unwrap();
        assert_eq!(task_status(&h, 1), "done");
    }

    #[test]
    fn settle_ignores_marker_pointing_to_other_task() {
        let h = hub();
        let (code, _claude, ck, agy, ak) = setup_room(&h);
        h.create_tasks(&ck, &[spec(None, "Design", "Việc 1", None)])
            .unwrap();
        h.dispatch_for_test(&code);
        let t = h.turn_start(agy).unwrap();
        h.begin_task_turn(agy, &t).unwrap();
        h.read(&ak).unwrap();
        // Marker trỏ tới việc khác việc được chọn: bỏ qua, xử lý theo câu trả lời.
        h.task_updated_in_turn.lock().unwrap().insert(agy, 999);
        h.settle_task_turn(
            agy,
            Instant::now(),
            false,
            &t,
            Some(("BLOCKED thiếu API", None)),
            None,
        )
        .unwrap();
        assert_eq!(task_status(&h, 1), "blocked");
        assert!(h.task_updated_in_turn.lock().unwrap().get(&agy).is_none());
    }

    #[test]
    fn message_grouping_and_asker_wake_follow_section_5() {
        let h = hub();
        let (code, claude, ck, agy, ak) = setup_room(&h);
        h.create_tasks(&ck, &[spec(None, "Design", "Vẽ trang chủ", None)]).unwrap();
        h.dispatch_for_test(&code);
        h.read(&ck).unwrap();

        // Antigravity chạy việc #1.
        let t = h.turn_start(agy).unwrap();
        h.begin_task_turn(agy, &t).unwrap();
        h.read(&ak).unwrap();

        // Tin thường trong lượt -> nhận task_id = Some(1).
        h.post_agent(&ak, "WIP đang vẽ", None).unwrap();
        let last = h.messages(&code, 0).unwrap().pop().unwrap();
        assert_eq!(last.task_id, Some(1));

        // BLOCKED không @ -> task_id = None (hiện ở chat chính), và không đánh thức Master theo luật cũ.
        let mid = h.post_turn_reply(agy, &t, "BLOCKED thiếu font").unwrap().unwrap();
        let msg = h.messages(&code, mid - 1).unwrap().remove(0);
        assert_eq!(msg.task_id, None);
        assert!(!h.has_wake(claude).unwrap());

        // ASK @Claude -> giữ task_id = Some(1) và đặt waiting_on = 'provider'.
        h.settle_task_turn(agy, Instant::now(), false, &t, Some(("ASK @Claude font gì?", None)), None).unwrap();
        // Đặt lại việc 1 sang waiting_on = provider.
        let t2 = h.turn_start(agy).unwrap();
        h.begin_task_turn(agy, &t2).unwrap();
        let ask_id = h.post_turn_reply(agy, &t2, "ASK @Claude dùng font nào?").unwrap().unwrap();
        assert_eq!(h.messages(&code, ask_id - 1).unwrap()[0].task_id, Some(1));
        h.settle_task_turn(agy, Instant::now(), false, &t2, Some(("ASK @Claude dùng font nào?", None)), None)
            .unwrap();

        // Claude trả lời câu hỏi trong việc #1 mà không @Antigravity -> vẫn đánh thức Antigravity và kế thừa task_id = Some(1).
        let ct = h.turn_start(claude).unwrap();
        assert_eq!(ct.inherited_task_id, Some(1));
        assert_eq!(ct.ask_asker_member_id, Some(agy));
        h.begin_task_turn(claude, &ct).unwrap();
        h.read(&ck).unwrap();
        h.read(&ak).unwrap();
        let ans_id = h.post_turn_reply(claude, &ct, "Dùng Be Vietnam Pro.").unwrap().unwrap();
        assert_eq!(h.messages(&code, ans_id - 1).unwrap()[0].task_id, Some(1));
        assert!(h.has_wake(agy).unwrap());
        h.settle_task_turn(claude, Instant::now(), false, &ct, Some(("Dùng Be Vietnam Pro.", None)), None)
            .unwrap();

        // Lượt được người dùng gọi -> task_id = None dù đang có việc mở.
        h.read(&ak).unwrap();
        h.post_user(&code, "@Antigravity giải thích nhanh").unwrap();
        let ut = h.turn_start(agy).unwrap();
        assert!(ut.woken_by_user);
        h.begin_task_turn(agy, &ut).unwrap();
        h.read(&ak).unwrap();
        let ureply = h.post_turn_reply(agy, &ut, "Giải thích ngắn.").unwrap().unwrap();
        assert_eq!(h.messages(&code, ureply - 1).unwrap()[0].task_id, None);
    }

    #[test]
    fn reset_interrupted_tasks_requeues_running_and_adds_missing_wake() {
        let h = hub();
        let (code, _claude, ck, agy, ak) = setup_room(&h);
        h.create_tasks(
            &ck,
            &[
                spec(Some("a"), "Design", "Việc A", None),
                spec(Some("b"), "Code", "Việc B", None),
            ],
        )
        .unwrap();
        h.dispatch_for_test(&code);
        let t = h.turn_start(agy).unwrap();
        h.begin_task_turn(agy, &t).unwrap();
        h.read(&ak).unwrap();
        assert!(!h.has_wake(agy).unwrap());
        assert_eq!(h.room_tasks(&code).unwrap()[0].tasks[0].state, "running");

        // Đặt lại: việc running của agent Strix mở về queued, tạo tin wake nếu thiếu; việc của phiên khác giữ nguyên.
        let count = h.reset_interrupted_tasks().unwrap();
        assert_eq!(count, 1);
        assert_eq!(h.reset_interrupted_tasks().unwrap(), 0);
        assert_eq!(h.room_tasks(&code).unwrap()[0].tasks[0].state, "queued");
        assert!(h.has_wake(agy).unwrap());
    }

    #[test]
    fn attach_and_provider_selection_and_limit_and_activity_work() {
        let proj = tempfile::tempdir().unwrap();
        let h = hub();
        let room = h
            .create_labels_room(
                proj.path().to_str().unwrap(),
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
                        label_ids: vec![label_id(&h, "Design"), label_id(&h, "Code")],
                        model: None,
                        effort: None,
                    },
                ],
            )
            .unwrap();
        let ms = h.members(&room.code).unwrap();
        let claude = ms.iter().find(|m| m.label == "Claude").unwrap().id;
        let agy = ms.iter().find(|m| m.label == "Antigravity").unwrap().id;
        let ck = member_key(&h, claude);
        let ak = member_key(&h, agy);
        h.read(&ck).unwrap();
        h.read(&ak).unwrap();

        // Hai provider đều có nhãn Code: bỏ trống provider -> ưu tiên không phải Master (Antigravity);
        // chỉ định provider sai nhãn -> lỗi ASK.
        assert!(
            h.create_tasks(
                &ck,
                &[TaskSpec {
                    ref_id: None,
                    label: "Design".into(),
                    provider: Some("claude".into()),
                    title: "Sai provider".into(),
                    brief: None,
                    after: None,
                }],
            )
            .unwrap_err()
            .to_string()
            .contains("ASK")
        );

        h.create_tasks(
            &ck,
            &[
                spec(Some("d"), "Design", "Vẽ UI", None),
                spec(Some("c"), "Code", "Viết code", Some(vec!["d"])),
            ],
        )
        .unwrap();
        h.dispatch_for_test(&room.code);
        let plans = h.room_tasks(&room.code).unwrap();
        assert_eq!(plans[0].tasks[1].member_id, agy);

        // Antigravity chạy việc 1, ghi lại activity và gửi file đính kèm -> gắn task_id = 1.
        std::fs::write(proj.path().join("ui.html"), "<div>ok</div>").unwrap();
        let t1 = h.turn_start(agy).unwrap();
        h.begin_task_turn(agy, &t1).unwrap();
        h.read(&ak).unwrap();
        {
            let _act = h.begin_activity(agy);
            h.plan(&ak, &[("Vẽ HTML".into(), "done".into())]).unwrap();
            h.note_agent_output(
                agy,
                br#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"1","name":"Write","input":{"file_path":"ui.html"}}]}}"#,
            );
            h.note_agent_output(
                agy,
                br#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"1","content":"ok"}]}}"#,
            );
            h.record_turn_activity(agy, &t1);
        }
        h.attach(&ak, "ui.html", Some("bản vẽ")).unwrap();
        let file_msg = h.messages(&room.code, 0).unwrap().pop().unwrap();
        assert_eq!(file_msg.task_id, Some(1));
        h.settle_task_turn(agy, Instant::now(), false, &t1, Some(("DONE ui.html", None)), None)
            .unwrap();

        let view1 = &h.room_tasks(&room.code).unwrap()[0].tasks[0];
        assert_eq!(view1.tool_count, 1);
        assert_eq!(view1.steps.len(), 1);
        assert_eq!(view1.tools.len(), 1);
        assert_eq!(view1.tools[0].tool, "Write");

        // Việc 2 nhận phụ thuộc #1 + file đính kèm trong briefing.
        let brief2 = h.read(&ak).unwrap();
        assert!(brief2.contains("- Phụ thuộc #1 (Design): Vẽ UI"), "{brief2}");
        assert!(brief2.contains("[Đính kèm: ui.html]"), "{brief2}");

        // Vượt quá MAX_OPEN_TASKS bị từ chối.
        let many: Vec<TaskSpec> = (0..MAX_OPEN_TASKS)
            .map(|i| spec(None, "Planning", &format!("V{i}"), None))
            .collect();
        assert!(h.create_tasks(&ck, &many).is_err());
    }

    #[test]
    fn dependent_task_receives_the_final_reply_of_its_dependency() {
        let proj = tempfile::tempdir().unwrap();
        let h = hub();
        let provider = |name: &str, master: bool, label: &str| NewRoomProvider {
            provider: name.into(),
            master,
            label_ids: vec![label_id(&h, label)],
            model: None,
            effort: None,
        };
        let room = h
            .create_labels_room(
                proj.path().to_str().unwrap(),
                &[
                    provider("claude", true, "Code"),
                    provider("antigravity", false, "Design"),
                    provider("codex", false, "Design review"),
                ],
            )
            .unwrap();
        let ms = h.members(&room.code).unwrap();
        let id_of = |label: &str| ms.iter().find(|m| m.label == label).unwrap().id;
        let (claude, agy, codex) = (id_of("Claude"), id_of("Antigravity"), id_of("Codex"));
        let (bk, ak, ck) = (
            member_key(&h, claude),
            member_key(&h, agy),
            member_key(&h, codex),
        );
        // A (Antigravity) -> B (Claude); C (Codex) độc lập.
        h.create_tasks(
            &bk,
            &[
                spec(Some("a"), "Design", "Khảo sát", None),
                spec(Some("b"), "Code", "Viết code", Some(vec!["a"])),
                spec(None, "Design review", "Việc riêng", None),
            ],
        )
        .unwrap();
        h.dispatch_for_test(&room.code);
        let turn = h.turn_start(agy).unwrap();
        h.begin_task_turn(agy, &turn).unwrap();
        h.read(&ak).unwrap();
        h.read(&bk).unwrap();
        h.read(&ck).unwrap();
        let reply = format!(
            "DONE khảo sát xong.\n{}\nKết luận: xem docs/khao-sat.md",
            "chi tiết ".repeat(40)
        );
        let msg = h.post_turn_reply(agy, &turn, &reply).unwrap().unwrap();
        h.settle_task_turn(agy, Instant::now(), false, &turn, Some((&reply, Some(msg))), None)
            .unwrap();
        let dep_section = |brief: &str| brief[brief.find("- Phụ thuộc #1").unwrap()..].to_string();

        // Tin đã hiện ở "Tin mới": không lặp nội dung.
        let brief = h.read(&bk).unwrap();
        assert_eq!(
            brief.matches("Kết luận: xem docs/khao-sat.md").count(),
            1,
            "{brief}"
        );
        let dep = dep_section(&brief);
        assert!(dep.contains(&format!("xem #{msg} ở trên")), "{dep}");
        assert!(!dep.contains("chi tiết"), "{dep}");

        // Đã đọc rồi: phần phụ thuộc mang cả câu trả lời, không lặp note tự cắt.
        let brief = h.read(&bk).unwrap();
        let dep = dep_section(&brief);
        assert!(dep.contains(&format!("Kết quả (#{msg}): {reply}")), "{dep}");
        assert_eq!(dep.matches("DONE khảo sát xong").count(), 1, "{dep}");
        assert!(!dep.contains(" — "), "{dep}");

        // Việc độc lập không nhận gì của A.
        let brief = h.read(&ck).unwrap();
        let brief_again = h.read(&ck).unwrap();
        assert!(
            brief.contains("Việc riêng") && !brief.contains("- Phụ thuộc"),
            "{brief}"
        );
        assert!(!brief_again.contains("docs/khao-sat.md"), "{brief_again}");

        // Note agent tự viết vẫn in; tin file gửi sau không thay câu trả lời; dài quá thì cắt.
        h.update_task(&ak, 1, "done", None, Some("nhớ cổng 8080"))
            .unwrap();
        std::fs::write(proj.path().join("a.md"), "a").unwrap();
        h.attach(&ak, "a.md", None).unwrap();
        h.conn()
            .execute(
                "UPDATE messages SET task_id = 1 WHERE body = 'FILE a.md'",
                [],
            )
            .unwrap();
        h.conn()
            .execute(
                "UPDATE messages SET body = ?2 WHERE id = ?1",
                params![msg, "dài ".repeat(4000)],
            )
            .unwrap();
        h.read(&bk).unwrap();
        let dep = dep_section(&h.read(&bk).unwrap());
        assert!(dep.contains(" — nhớ cổng 8080 [Đính kèm: a.md]"), "{dep}");
        assert!(dep.contains(&format!("Kết quả (#{msg}): dài")), "{dep}");
        assert!(
            dep.contains(&format!("hub_history message_id={msg}")),
            "{dep}"
        );
        assert!(text::estimate_tokens(&dep) < 2300, "{}", text::estimate_tokens(&dep));
    }

    /// Phòng có việc #1 (Design) và #2 (Code) chờ #1; lượt làm #1 đã bắt đầu.
    fn chained_turn(h: &Hub) -> (String, i64, String, String, TurnStart) {
        let (code, _claude, ck, agy, ak) = setup_room(h);
        h.create_tasks(
            &ck,
            &[
                spec(Some("a"), "Design", "Vẽ", None),
                spec(Some("b"), "Code", "Viết code", Some(vec!["a"])),
            ],
        )
        .unwrap();
        h.dispatch_for_test(&code);
        let turn = h.turn_start(agy).unwrap();
        h.begin_task_turn(agy, &turn).unwrap();
        h.read(&ak).unwrap();
        (code, agy, ak, ck, turn)
    }

    /// Phần phụ thuộc trong gói bối cảnh của việc sau, sau khi các tin mới đã đọc.
    fn dependency_of(h: &Hub, key: &str) -> String {
        h.read(key).unwrap();
        let brief = h.read(key).unwrap();
        brief[brief.find("- Phụ thuộc #1").unwrap()..].to_string()
    }

    #[test]
    fn reply_to_the_user_is_still_the_result_of_the_task() {
        let h = hub();
        let (code, agy, ak, ck, turn) = chained_turn(&h);
        h.post_agent(&ak, "WIP đang vẽ", None).unwrap();
        let ask = "ASK dùng màu nào?";
        let ask_id = h.post_turn_reply(agy, &turn, ask).unwrap();
        h.settle_task_turn(agy, Instant::now(), false, &turn, Some((ask, ask_id)), None)
            .unwrap();
        h.post_user(&code, "@Antigravity Dùng màu xanh.").unwrap();
        let turn = h.turn_start(agy).unwrap();
        assert!(turn.woken_by_user);
        h.begin_task_turn(agy, &turn).unwrap();
        h.update_task(&ak, 1, "done", None, Some("Bản vẽ màu xanh"))
            .unwrap();
        let reply = "DONE bản vẽ cuối ở docs/a.md";
        let msg = h.post_turn_reply(agy, &turn, reply).unwrap().unwrap();
        assert_eq!(h.messages(&code, 0).unwrap().last().unwrap().task_id, None);
        h.settle_task_turn(agy, Instant::now(), false, &turn, Some((reply, Some(msg))), None)
            .unwrap();
        let dep = dependency_of(&h, &ck);
        assert!(dep.contains(&format!("Kết quả (#{msg}): {reply}")), "{dep}");
    }

    #[test]
    fn failed_turn_after_done_passes_no_progress_message_as_result() {
        let h = hub();
        let (_code, agy, ak, ck, turn) = chained_turn(&h);
        h.post_agent(&ak, "WIP đang vẽ", None).unwrap();
        h.update_task(&ak, 1, "done", None, Some("xong bản nháp"))
            .unwrap();
        h.settle_task_turn(agy, Instant::now(), false, &turn, None, Some("quá giờ"))
            .unwrap();
        let dep = dependency_of(&h, &ck);
        assert!(dep.contains("xong bản nháp"), "{dep}");
        assert!(!dep.contains("Kết quả"), "{dep}");
    }

    #[test]
    fn mark_done_by_user_passes_no_progress_message_as_result() {
        let h = hub();
        let (_code, agy, ak, ck, turn) = chained_turn(&h);
        h.post_agent(&ak, "WIP đang vẽ", None).unwrap();
        let reply = "DONE bản vẽ cuối ở docs/a.md";
        let msg = h.post_turn_reply(agy, &turn, reply).unwrap();
        h.task_action(1, "done").unwrap();
        h.settle_task_turn(agy, Instant::now(), false, &turn, Some((reply, msg)), None)
            .unwrap();
        let dep = dependency_of(&h, &ck);
        assert!(!dep.contains("Kết quả"), "{dep}");
    }

    #[test]
    fn skipped_duplicate_reply_is_still_the_result() {
        let h = hub();
        let (code, agy, ak, ck, turn) = chained_turn(&h);
        let reply = "DONE bản vẽ cuối ở docs/a.md";
        h.post_agent(&ak, reply, None).unwrap();
        let msg = h.messages(&code, 0).unwrap().last().unwrap().id;
        h.post_agent(&ak, "WIP dọn file tạm", None).unwrap();
        let reused = h.post_turn_reply(agy, &turn, reply).unwrap();
        assert_eq!(reused, Some(msg));
        h.settle_task_turn(agy, Instant::now(), false, &turn, Some((reply, reused)), None)
            .unwrap();
        let dep = dependency_of(&h, &ck);
        assert!(dep.contains(reply), "{dep}");
        assert!(!dep.contains("dọn file tạm"), "{dep}");
    }

    #[test]
    fn note_survives_when_the_result_is_too_long_to_quote() {
        let h = hub();
        let (code, _claude, ck, _agy, ak) = setup_room(&h);
        let refs = ["a", "b", "c", "d", "e"];
        let mut specs: Vec<_> = refs
            .iter()
            .map(|r| spec(Some(r), "Design", "Vẽ", None))
            .collect();
        specs.push(spec(None, "Code", "Viết code", Some(refs.to_vec())));
        h.create_tasks(&ck, &specs).unwrap();
        for id in 1..=5 {
            h.post_agent(&ak, &format!("kết quả {id}"), None).unwrap();
            let body = format!("tóm tắt {id} {}", "dài ".repeat(4000));
            let conn = h.conn();
            let msg: i64 = conn
                .query_row("SELECT max(id) FROM messages", [], |r| r.get(0))
                .unwrap();
            conn.execute(
                "UPDATE messages SET body = ?2 WHERE id = ?1",
                params![msg, body],
            )
            .unwrap();
            conn.execute(
                "UPDATE tasks SET status = 'done', note = ?2, result_msg_id = ?3 WHERE id = ?1",
                params![id, format!("tóm tắt {id}"), msg],
            )
            .unwrap();
        }
        h.dispatch_for_test(&code);
        h.read(&ck).unwrap();
        let brief = h.read(&ck).unwrap();
        // Bốn kết quả đầu được trích; kết quả thứ năm hết chỗ nhưng còn tóm tắt.
        let last = &brief[brief.find("- Phụ thuộc #5").unwrap()..];
        assert!(last.contains(" — tóm tắt 5"), "{last}");
        assert!(!last.contains("dài dài"), "{last}");
    }

    #[test]
    fn question_is_not_kept_as_the_result() {
        let h = hub();
        let (_code, agy, _ak, ck, turn) = chained_turn(&h);
        let ask = "ASK dùng màu nào?";
        let msg = h.post_turn_reply(agy, &turn, ask).unwrap();
        h.settle_task_turn(agy, Instant::now(), false, &turn, Some((ask, msg)), None)
            .unwrap();
        h.task_action(1, "done").unwrap();
        let dep = dependency_of(&h, &ck);
        assert!(!dep.contains("Kết quả"), "{dep}");
    }

    #[test]
    fn question_or_blocker_after_explicit_done_is_not_kept_as_the_result() {
        for reply in [
            "ASK có triển khai thử không?",
            "BLOCKED chưa có môi trường thử",
        ] {
            let h = hub();
            let (_code, agy, ak, ck, turn) = chained_turn(&h);
            h.update_task(&ak, 1, "done", None, Some("Bản vẽ đã xong"))
                .unwrap();
            let msg = h.post_turn_reply(agy, &turn, reply).unwrap();
            assert!(msg.is_some());
            h.settle_task_turn(agy, Instant::now(), false, &turn, Some((reply, msg)), None)
                .unwrap();
            assert_eq!(task_status(&h, 1), "done");
            assert_eq!(task_status(&h, 2), "queued");
            let dep = dependency_of(&h, &ck);
            assert!(dep.contains("Bản vẽ đã xong"), "{dep}");
            assert!(!dep.contains("Kết quả"), "{dep}");
        }
    }

    #[test]
    fn dependent_task_waits_for_the_turn_that_marked_its_dependency_done() {
        let h = hub();
        let (_code, claude, ck, agy, ak) = setup_room(&h);
        h.create_tasks(
            &ck,
            &[
                spec(Some("a"), "Design", "Vẽ", None),
                spec(Some("b"), "Code", "Viết code", Some(vec!["a"])),
            ],
        )
        .unwrap();
        h.dispatch_for_test(&_code);
        let turn = h.turn_start(agy).unwrap();
        h.begin_task_turn(agy, &turn).unwrap();
        h.read(&ak).unwrap();
        h.post_agent(&ak, "WIP đang vẽ", None).unwrap();
        h.update_task(&ak, 1, "done", None, None).unwrap();
        assert_eq!(task_status(&h, 2), "todo");
        let plans = h.room_tasks(&_code).unwrap();
        assert_eq!(plans[0].tasks[1].state, "waiting_dep");
        assert_eq!(plans[0].tasks[1].waiting_for.as_deref(), Some("Design"));

        // Lượt của người khác chốt giữa chừng cũng không thả việc phụ thuộc.
        let other = h.turn_start(claude).unwrap();
        h.settle_task_turn(claude, Instant::now(), false, &other, Some(("ok", None)), None)
            .unwrap();
        assert_eq!(task_status(&h, 2), "todo");

        // Câu trả lời cuối bắt đầu bằng "FILE " nhưng không kèm file vẫn là kết quả.
        let reply = "FILE docs/a.md là bản vẽ cuối";
        let msg = h.post_turn_reply(agy, &turn, reply).unwrap().unwrap();
        h.settle_task_turn(agy, Instant::now(), false, &turn, Some((reply, Some(msg))), None)
            .unwrap();
        assert_eq!(task_status(&h, 2), "queued");
        h.read(&ck).unwrap();
        let brief = h.read(&ck).unwrap();
        assert!(brief.contains(&format!("Kết quả (#{msg}): {reply}")), "{brief}");
    }

    #[test]
    fn restart_releases_tasks_held_by_an_unfinished_turn() {
        let h = hub();
        let (code, _claude, ck, agy, ak) = setup_room(&h);
        h.create_tasks(
            &ck,
            &[
                spec(Some("a"), "Design", "Vẽ", None),
                spec(Some("b"), "Code", "Viết code", Some(vec!["a"])),
            ],
        )
        .unwrap();
        h.dispatch_for_test(&code);
        let turn = h.turn_start(agy).unwrap();
        h.begin_task_turn(agy, &turn).unwrap();
        h.update_task(&ak, 1, "done", None, None).unwrap();
        assert_eq!(task_status(&h, 2), "todo");

        // Hub khởi động lại: bảng tạm không còn.
        h.conn()
            .execute("DELETE FROM temp.pending_results", [])
            .unwrap();
        h.reset_interrupted_tasks().unwrap();
        assert_eq!(task_status(&h, 2), "queued");
    }
}
