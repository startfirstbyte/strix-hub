-- v7 -> v8: duyệt cấp quyền cho agent (lệnh bị chặn chờ người dùng duyệt, quy tắc đã duyệt)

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

-- Quy tắc đã duyệt. "always" dùng cho mọi agent của dự án; "once" chỉ cho lượt kế của một agent
CREATE TABLE permission_rules (
  id          INTEGER PRIMARY KEY,
  project_id  INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
  provider    TEXT NOT NULL,                -- claude_code hoặc antigravity
  rule        TEXT NOT NULL,                -- đúng chuỗi dùng với provider; với antigravity là chuỗi ghi vào settings.json
  scope       TEXT NOT NULL CHECK (scope IN ('once','always')),
  member_id   INTEGER REFERENCES members(id) ON DELETE SET NULL,  -- agent được dùng, khi scope = 'once'
  preexisting INTEGER NOT NULL DEFAULT 0,   -- quy tắc đã có sẵn trong file agy trước khi Strix ghi: không bao giờ xoá
  written     INTEGER NOT NULL DEFAULT 0,   -- antigravity: đang nằm trong settings.json
  used        INTEGER NOT NULL DEFAULT 0,   -- scope = 'once': đã dùng xong
  created_at  INTEGER NOT NULL DEFAULT (unixepoch()),
  created_from_request INTEGER REFERENCES permission_requests(id) ON DELETE SET NULL
);
CREATE INDEX idx_permrules_project ON permission_rules(project_id, provider);
