-- v15 -> v16: luồng phân công theo nhãn và công việc (#63).

ALTER TABLE rooms ADD COLUMN flow TEXT NOT NULL DEFAULT 'roles' CHECK (flow IN ('roles','labels'));
ALTER TABLE rooms ADD COLUMN master_member_id INTEGER;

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
  finished_at INTEGER
);
CREATE INDEX idx_tasks_plan ON tasks(plan_id, id);
CREATE INDEX idx_tasks_member ON tasks(member_id, status);

CREATE TABLE task_deps (
  task_id     INTEGER NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
  depends_on  INTEGER NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
  PRIMARY KEY (task_id, depends_on)
);

ALTER TABLE messages ADD COLUMN task_id INTEGER REFERENCES tasks(id) ON DELETE SET NULL;
