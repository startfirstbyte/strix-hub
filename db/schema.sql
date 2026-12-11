PRAGMA journal_mode = WAL;
PRAGMA synchronous  = NORMAL;
PRAGMA foreign_keys = ON;
PRAGMA busy_timeout = 5000;

-- App AI đã bật kết nối MCP (màn Kết nối app AI)
CREATE TABLE app_connections (
  app           TEXT PRIMARY KEY CHECK (app IN ('claude_code','claude_desktop','antigravity')),
  config_path   TEXT NOT NULL,              -- file cấu hình MCP Hub đã ghi
  backup_path   TEXT,                       -- bản sao trước khi ghi
  enabled_at    INTEGER,
  first_seen_at INTEGER                     -- lần đầu app gọi vào Hub
);

-- Dự án = một thư mục trên máy
CREATE TABLE projects (
  id          INTEGER PRIMARY KEY,
  name        TEXT NOT NULL,
  folder      TEXT NOT NULL UNIQUE,         -- C:\Users\...\api-server
  collapsed   INTEGER NOT NULL DEFAULT 0,   -- trạng thái đóng/mở ở menu
  memory_file_hash  TEXT,                   -- không còn dùng (trí nhớ dự án đã bỏ)
  memory_version INTEGER NOT NULL DEFAULT 0, -- không còn dùng
  created_at  INTEGER NOT NULL DEFAULT (unixepoch())
);

-- Vai: 4 vai mặc định, vai thêm từ mẫu hoặc tự viết
CREATE TABLE roles (
  id          INTEGER PRIMARY KEY,
  name        TEXT NOT NULL UNIQUE,
  icon        TEXT NOT NULL,                -- tên icon trong bộ icon
  color       TEXT,                         -- token màu, vd 'arch'
  template_id TEXT,                         -- mẫu gốc; NULL = vai tự viết
  instructions TEXT NOT NULL,
  edited      INTEGER NOT NULL DEFAULT 0    -- 1 = đã sửa so với mẫu
);

CREATE TABLE rooms (
  id          INTEGER PRIMARY KEY,
  code        TEXT NOT NULL UNIQUE,         -- phần cuối link /r/<code>
  project_id  INTEGER REFERENCES projects(id) ON DELETE SET NULL,
  name        TEXT NOT NULL,
  goal        TEXT NOT NULL DEFAULT '',
  max_members INTEGER,                      -- NULL = không giới hạn
  mode        TEXT NOT NULL DEFAULT 'review' CHECK (mode IN ('review','auto')),
  writer_member_id INTEGER,                 -- thành viên duy nhất được ghi file
  status      TEXT NOT NULL DEFAULT 'open' CHECK (status IN ('open','closed')),
  closed_at   INTEGER,                      -- cho tuỳ chọn xoá phòng đã đóng sau N ngày
  pinned      INTEGER NOT NULL DEFAULT 0,
  last_opened_at INTEGER,                   -- cho mục Gần đây
  summary     TEXT NOT NULL DEFAULT '',     -- không còn dùng (tóm tắt của thư ký cũ)
  summary_upto_msg_id INTEGER,              -- không còn dùng
  summary_version INTEGER NOT NULL DEFAULT 0,  -- không còn dùng
  secretary_member_id INTEGER,              -- không còn dùng (đã bỏ thư ký)
  turn_limit_per_hour INTEGER NOT NULL DEFAULT 30, -- quá thì Hub dừng và hỏi bạn
  flow        TEXT NOT NULL DEFAULT 'roles' CHECK (flow IN ('roles','labels')),
  master_member_id INTEGER,
  created_at  INTEGER NOT NULL DEFAULT (unixepoch())
);
CREATE INDEX idx_rooms_recent ON rooms(last_opened_at DESC);
CREATE INDEX idx_rooms_project ON rooms(project_id, status);

-- Thành viên = một phiên agent trong phòng
CREATE TABLE members (
  id          INTEGER PRIMARY KEY,
  room_id     INTEGER NOT NULL REFERENCES rooms(id) ON DELETE CASCADE,
  app         TEXT NOT NULL,                -- claude_code, antigravity, gemini_cli (secretary: thành viên cũ, đã removed)
  label       TEXT NOT NULL,                -- 'Claude Code 2'
  model       TEXT,                         -- agent tự báo
  folder      TEXT,                         -- thư mục làm việc của phiên
  session_key TEXT NOT NULL,                -- nhận lại chỗ khi vào lại (app + thư mục + phiên)
  role_id     INTEGER REFERENCES roles(id), -- NULL = chưa có vai
  observer    INTEGER NOT NULL DEFAULT 0,   -- Chỉ quan sát
  launched_by_hub INTEGER NOT NULL DEFAULT 0,
  wake_mode   TEXT NOT NULL DEFAULT 'resume' CHECK (wake_mode IN ('resume','listen')),
  cli_session_id TEXT,                      -- id phiên để resume (claude -p --resume)
  pid         INTEGER,                      -- tiến trình Hub đang chạy cho lượt này, nếu có
  status      TEXT NOT NULL DEFAULT 'waiting_role'
              CHECK (status IN ('waiting_role','waiting','working','offline','removed')),
  last_seen_at INTEGER,
  read_upto_msg_id INTEGER,                 -- đã đọc tới tin nào
  summary_seen_version INTEGER NOT NULL DEFAULT 0, -- -1 = lượt đọc tới gửi đủ gói bối cảnh
  memory_seen_version  INTEGER NOT NULL DEFAULT 0, -- không còn dùng
  turn_window_at INTEGER,                   -- đầu cửa sổ đếm lượt
  turns_in_window INTEGER NOT NULL DEFAULT 0,
  session_tokens INTEGER NOT NULL DEFAULT 0, -- ước lượng; vượt ngưỡng thì mở phiên mới
  session_context_window INTEGER,            -- cửa sổ ngữ cảnh đo được của phiên
  wake_after  INTEGER,                      -- gom tin: đánh thức sau thời điểm này
  git_branch  TEXT,                         -- nhánh trong thư mục của phiên (worktree), Hub tự đọc
  effort      TEXT,                         -- mức effort đã chọn khi Strix mở agent
  wake_error  TEXT,                         -- agent Strix mở: lỗi của lượt hỏng gần nhất; NULL = lượt cuối chạy được
  wake_error_at INTEGER,
  idle_since  INTEGER,                      -- không còn dùng (phiên cửa sổ đã bỏ)
  slept_at    INTEGER,                      -- không còn dùng (phiên cửa sổ đã bỏ)
  joined_at   INTEGER NOT NULL DEFAULT (unixepoch()),
  UNIQUE (room_id, session_key)
);
CREATE INDEX idx_members_room ON members(room_id, status);

CREATE TABLE messages (
  id          INTEGER PRIMARY KEY,
  room_id     INTEGER NOT NULL REFERENCES rooms(id) ON DELETE CASCADE,
  member_id   INTEGER REFERENCES members(id),  -- NULL = người dùng hoặc hệ thống
  kind        TEXT NOT NULL DEFAULT 'chat'
              CHECK (kind IN ('chat','event','handoff')),
  role_name   TEXT,                         -- vai lúc gửi, giữ lịch sử đổi vai
  to_role_id  INTEGER REFERENCES roles(id), -- nhắn riêng bằng @vai
  reply_to_id INTEGER REFERENCES messages(id),
  body        TEXT NOT NULL,
  tokens      INTEGER,                      -- ước lượng; tin quá 1.500 bị trả lại
  task_id     INTEGER REFERENCES tasks(id) ON DELETE SET NULL,
  created_at  INTEGER NOT NULL DEFAULT (unixepoch())
);
CREATE INDEX idx_messages_room ON messages(room_id, id);

-- Hộp thư: tin nào còn chờ giao cho thành viên nào
CREATE TABLE inbox (
  member_id   INTEGER NOT NULL REFERENCES members(id) ON DELETE CASCADE,
  message_id  INTEGER NOT NULL REFERENCES messages(id) ON DELETE CASCADE,
  wake        INTEGER NOT NULL DEFAULT 1,   -- 0 = không đánh thức, chỉ đọc ở lượt sau
  delivered_at INTEGER,
  PRIMARY KEY (member_id, message_id)
);
CREATE INDEX idx_inbox_pending ON inbox(member_id) WHERE delivered_at IS NULL;

CREATE TABLE handoffs (
  id          INTEGER PRIMARY KEY,
  room_id     INTEGER NOT NULL REFERENCES rooms(id) ON DELETE CASCADE,
  message_id  INTEGER NOT NULL REFERENCES messages(id),
  from_member_id INTEGER REFERENCES members(id),
  to_role_id  INTEGER NOT NULL REFERENCES roles(id),
  brief       TEXT NOT NULL,
  status      TEXT NOT NULL DEFAULT 'proposed' CHECK (status IN ('proposed','approved','declined')),
  decided_at  INTEGER
);

-- Nhãn công việc cho luồng phân công theo provider (flow = 'labels')
CREATE TABLE labels (
  id          INTEGER PRIMARY KEY,
  name        TEXT NOT NULL UNIQUE COLLATE NOCASE,
  builtin     INTEGER NOT NULL DEFAULT 0,
  writes_code INTEGER NOT NULL DEFAULT 0,   -- chỉ nhãn Code
  instructions TEXT NOT NULL DEFAULT '',    -- nhãn tự tạo để trống
  created_at  INTEGER NOT NULL DEFAULT (unixepoch())
);

CREATE TABLE member_labels (
  member_id   INTEGER NOT NULL REFERENCES members(id) ON DELETE CASCADE,
  label_id    INTEGER NOT NULL REFERENCES labels(id),
  PRIMARY KEY (member_id, label_id)
);

CREATE TABLE plans (
  id          INTEGER PRIMARY KEY,
  room_id     INTEGER NOT NULL REFERENCES rooms(id) ON DELETE CASCADE,
  message_id  INTEGER,                      -- tin Master mà khối việc nằm ngay dưới; NULL = theo created_at
  reported_at INTEGER,                      -- đã gọi Master tổng hợp
  created_at  INTEGER NOT NULL DEFAULT (unixepoch())
);
CREATE INDEX idx_plans_room ON plans(room_id, id);

CREATE TABLE tasks (
  id          INTEGER PRIMARY KEY,
  plan_id     INTEGER NOT NULL REFERENCES plans(id) ON DELETE CASCADE,
  member_id   INTEGER NOT NULL REFERENCES members(id) ON DELETE CASCADE,
  label_id    INTEGER NOT NULL REFERENCES labels(id),
  title       TEXT NOT NULL,
  brief       TEXT NOT NULL DEFAULT '',
  status      TEXT NOT NULL DEFAULT 'todo'
              CHECK (status IN ('todo','queued','running','done','blocked','failed','cancelled')),
  waiting_on  TEXT CHECK (waiting_on IN ('user','provider')),
  note        TEXT,                         -- kết quả ngắn, lý do bị chặn hoặc lỗi
  run_seconds INTEGER NOT NULL DEFAULT 0,
  tool_count  INTEGER NOT NULL DEFAULT 0,
  steps_json  TEXT NOT NULL DEFAULT '[]',
  tools_json  TEXT NOT NULL DEFAULT '[]',   -- tối đa 20 công cụ cuối
  created_at  INTEGER NOT NULL DEFAULT (unixepoch()),
  finished_at INTEGER,
  result_msg_id INTEGER REFERENCES messages(id) ON DELETE SET NULL -- câu trả lời cuối của lượt làm xong việc
);
CREATE INDEX idx_tasks_plan ON tasks(plan_id, id);
CREATE INDEX idx_tasks_member ON tasks(member_id, status);

CREATE TABLE task_deps (
  task_id     INTEGER NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
  depends_on  INTEGER NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
  PRIMARY KEY (task_id, depends_on)
);

-- Không còn dùng (đã bỏ Memo), giữ lại dữ liệu cũ: quyết định, ràng buộc, câu hỏi mở của phòng
CREATE TABLE room_notes (
  id          INTEGER PRIMARY KEY,
  room_id     INTEGER NOT NULL REFERENCES rooms(id) ON DELETE CASCADE,
  kind        TEXT NOT NULL CHECK (kind IN ('decision','constraint','question')),
  text        TEXT NOT NULL,
  member_id   INTEGER REFERENCES members(id),
  resolved    INTEGER NOT NULL DEFAULT 0,
  created_at  INTEGER NOT NULL DEFAULT (unixepoch())
);

-- Yêu cầu quyền (ghi file, chạy lệnh) chờ người dùng duyệt
CREATE TABLE approvals (
  id          INTEGER PRIMARY KEY,
  room_id     INTEGER NOT NULL REFERENCES rooms(id) ON DELETE CASCADE,
  member_id   INTEGER NOT NULL REFERENCES members(id) ON DELETE CASCADE,
  tool        TEXT NOT NULL,                -- vd Edit, Bash
  target      TEXT NOT NULL,                -- đường dẫn file hoặc câu lệnh
  reason      TEXT NOT NULL,                -- vì sao bị coi là nguy hiểm
  status      TEXT NOT NULL DEFAULT 'pending' CHECK (status IN ('pending','allowed','denied')),
  created_at  INTEGER NOT NULL DEFAULT (unixepoch()),
  decided_at  INTEGER
);
CREATE INDEX idx_approvals_pending ON approvals(room_id) WHERE status = 'pending';

-- Không còn dùng (đã bỏ thư ký), giữ lại dữ liệu cũ: bản tin của thư ký và câu trả lời
CREATE TABLE digests (
  id          INTEGER PRIMARY KEY,
  room_id     INTEGER NOT NULL REFERENCES rooms(id) ON DELETE CASCADE,
  kind        TEXT NOT NULL CHECK (kind IN ('digest','answer')),
  question    TEXT,                         -- câu bạn hỏi, khi kind = 'answer'
  body        TEXT NOT NULL,
  from_msg_id INTEGER,                      -- khoảng tin đã đọc để viết
  upto_msg_id INTEGER,
  created_at  INTEGER NOT NULL DEFAULT (unixepoch())
);
CREATE INDEX idx_digests_room ON digests(room_id, id);

-- Không còn dùng (đã bỏ Memo), giữ lại dữ liệu cũ: trí nhớ dự án
CREATE TABLE project_memory (
  id          INTEGER PRIMARY KEY,
  project_id  INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
  kind        TEXT NOT NULL CHECK (kind IN ('decision','constraint','fact')),
  text        TEXT NOT NULL,
  status      TEXT NOT NULL DEFAULT 'proposed'
              CHECK (status IN ('proposed','active','remove_proposed')),
  source_room_id INTEGER REFERENCES rooms(id) ON DELETE SET NULL,      -- phòng sinh ra mục này
  source_note_id INTEGER REFERENCES room_notes(id) ON DELETE SET NULL,
  proposed_by INTEGER REFERENCES members(id) ON DELETE SET NULL,       -- NULL = người dùng
  created_at  INTEGER NOT NULL DEFAULT (unixepoch()),
  accepted_at INTEGER,
  updated_at  INTEGER
);
CREATE INDEX idx_memory_project ON project_memory(project_id, status);

-- File agent gửi vào phòng (hub_attach)
CREATE TABLE attachments (
  id          INTEGER PRIMARY KEY,
  room_id     INTEGER NOT NULL REFERENCES rooms(id) ON DELETE CASCADE,
  message_id  INTEGER REFERENCES messages(id) ON DELETE SET NULL,
  member_id   INTEGER REFERENCES members(id) ON DELETE SET NULL,
  path        TEXT NOT NULL,                -- tương đối với thư mục dự án, dấu '/'
  name        TEXT NOT NULL,
  mime        TEXT NOT NULL,
  bytes       INTEGER NOT NULL,
  sha256      TEXT NOT NULL,
  note        TEXT,
  created_at  INTEGER NOT NULL DEFAULT (unixepoch())
);
CREATE INDEX idx_attachments_room ON attachments(room_id, id);

-- Trạng thái git của thư mục dự án, Hub đọc mỗi 10 giây khi phòng hoạt động
CREATE TABLE room_git (
  room_id     INTEGER PRIMARY KEY REFERENCES rooms(id) ON DELETE CASCADE,
  branch      TEXT,
  upstream    TEXT,
  ahead       INTEGER NOT NULL DEFAULT 0,
  behind      INTEGER NOT NULL DEFAULT 0,
  dirty       INTEGER NOT NULL DEFAULT 0,  -- số file đang sửa
  repo        TEXT,                        -- owner/name từ remote origin trên GitHub
  checked_at  INTEGER NOT NULL DEFAULT (unixepoch())
);

-- PR gắn với phòng (theo nhánh, agent nhắc tới, hoặc người dùng gắn)
CREATE TABLE room_prs (
  room_id     INTEGER NOT NULL REFERENCES rooms(id) ON DELETE CASCADE,
  repo        TEXT NOT NULL,
  number      INTEGER NOT NULL,
  linked_by   TEXT NOT NULL CHECK (linked_by IN ('branch','agent','user')),
  title       TEXT NOT NULL DEFAULT '',
  url         TEXT NOT NULL DEFAULT '',
  state       TEXT NOT NULL DEFAULT 'unknown',  -- open, draft, merged, closed, unknown
  checks      TEXT NOT NULL DEFAULT 'none',     -- pass, fail, pending, none
  failing     TEXT NOT NULL DEFAULT '',         -- tên các check lỗi, cách nhau dấu phẩy
  review      TEXT NOT NULL DEFAULT '',         -- approved, changes_requested, review_required, ''
  conflict    INTEGER NOT NULL DEFAULT 0,
  additions   INTEGER NOT NULL DEFAULT 0,
  deletions   INTEGER NOT NULL DEFAULT 0,
  comments    INTEGER NOT NULL DEFAULT 0,
  checked_at  INTEGER,
  PRIMARY KEY (room_id, repo, number)
);

-- Yêu cầu cấp quyền của agent: lệnh hoặc công cụ bị từ chối, chờ người dùng duyệt
CREATE TABLE permission_requests (
  id          INTEGER PRIMARY KEY,
  room_id     INTEGER NOT NULL REFERENCES rooms(id) ON DELETE CASCADE,
  member_id   INTEGER NOT NULL REFERENCES members(id) ON DELETE CASCADE,
  provider    TEXT NOT NULL,                -- claude_code hoặc antigravity (cùng giá trị members.app)
  tool_name   TEXT NOT NULL DEFAULT '',     -- vd Bash, Edit
  input_json  TEXT NOT NULL DEFAULT '{}',   -- tham số công cụ bị chặn, như agent gửi
  command     TEXT NOT NULL DEFAULT '',     -- chuỗi hiện cho người dùng: lệnh Bash, hoặc đường dẫn/tóm tắt
  rule        TEXT NOT NULL DEFAULT '',     -- quy tắc đề xuất kiểu Claude, vd Bash(npx tsc:*); người dùng sửa được
  dangerous   INTEGER NOT NULL DEFAULT 0,   -- 1 = khớp danh sách nguy hiểm: không được "luôn cho phép"
  status      TEXT NOT NULL DEFAULT 'pending'
              CHECK (status IN ('pending','approved_once','approved_always','denied','expired')),
  decided_note TEXT,
  created_at  INTEGER NOT NULL DEFAULT (unixepoch()),
  decided_at  INTEGER
);
CREATE INDEX idx_permreq_room ON permission_requests(room_id, status);

-- Quy tắc đã duyệt. "always" dùng cho mọi agent của dự án (hoặc chỉ agent giữ vai role_id);
-- "once" chỉ cho lượt kế của một agent
CREATE TABLE permission_rules (
  id          INTEGER PRIMARY KEY,
  project_id  INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
  provider    TEXT NOT NULL,                -- claude_code hoặc antigravity
  rule        TEXT NOT NULL,                -- đúng chuỗi dùng với provider; với antigravity là chuỗi ghi vào settings.json
  scope       TEXT NOT NULL CHECK (scope IN ('once','always')),
  member_id   INTEGER REFERENCES members(id) ON DELETE SET NULL,  -- agent được dùng, khi scope = 'once'
  role_id     INTEGER REFERENCES roles(id) ON DELETE CASCADE,     -- scope = 'always': NULL = cả dự án, có = chỉ vai này
  preexisting INTEGER NOT NULL DEFAULT 0,   -- quy tắc đã có sẵn trong file agy trước khi Strix ghi: không bao giờ xoá
  written     INTEGER NOT NULL DEFAULT 0,   -- antigravity: đang nằm trong settings.json
  used        INTEGER NOT NULL DEFAULT 0,   -- scope = 'once': đã dùng xong
  created_at  INTEGER NOT NULL DEFAULT (unixepoch()),
  created_from_request INTEGER REFERENCES permission_requests(id) ON DELETE SET NULL
);
CREATE INDEX idx_permrules_project ON permission_rules(project_id, provider);

-- Token cục bộ Hub sinh khi cài, ghi sẵn vào cấu hình MCP các app
CREATE TABLE settings (
  key   TEXT PRIMARY KEY,                   -- 'local_token_hash', 'port', 'danger_patterns',
                                            -- 'context_budget_tokens' (8000), 'closed_room_retention_days' (NULL = tắt),
                                            -- 'approval_retention_days' (90), 'log_retention_days' (14), 'last_vacuum_at'
  value TEXT NOT NULL
);

-- Tìm kiếm tiếng Việt có hoặc không dấu
CREATE VIRTUAL TABLE messages_fts USING fts5(body, content='messages', content_rowid='id',
  tokenize='unicode61 remove_diacritics 2');
CREATE TRIGGER messages_ai AFTER INSERT ON messages BEGIN
  INSERT INTO messages_fts(rowid, body) VALUES (new.id, new.body);
END;
CREATE TRIGGER messages_ad AFTER DELETE ON messages BEGIN
  INSERT INTO messages_fts(messages_fts, rowid, body) VALUES ('delete', old.id, old.body);
END;

-- Không còn dùng cùng project_memory
CREATE VIRTUAL TABLE project_memory_fts USING fts5(text, content='project_memory', content_rowid='id',
  tokenize='unicode61 remove_diacritics 2');
CREATE TRIGGER project_memory_ai AFTER INSERT ON project_memory BEGIN
  INSERT INTO project_memory_fts(rowid, text) VALUES (new.id, new.text);
END;
CREATE TRIGGER project_memory_ad AFTER DELETE ON project_memory BEGIN
  INSERT INTO project_memory_fts(project_memory_fts, rowid, text) VALUES ('delete', old.id, old.text);
END;
CREATE TRIGGER project_memory_au AFTER UPDATE OF text ON project_memory BEGIN
  INSERT INTO project_memory_fts(project_memory_fts, rowid, text) VALUES ('delete', old.id, old.text);
  INSERT INTO project_memory_fts(rowid, text) VALUES (new.id, new.text);
END;
