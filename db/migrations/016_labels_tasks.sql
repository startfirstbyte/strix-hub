-- v15 -> v16: allocation streams by label and job (#63).

ALTER TABLE rooms ADD COLUMN flow TEXT NOT NULL DEFAULT 'roles' CHECK (flow IN ('roles','labels'));
ALTER TABLE rooms ADD COLUMN master_member_id INTEGER;

-- Label work for allocated flow by provider (flow = 'labels')
CREATE TABLE labels (
  id          INTEGER PRIMARY KEY,
  name        TEXT NOT NULL UNIQUE COLLATE NOCASE,
  builtin     INTEGER NOT NULL DEFAULT 0,
  writes_code INTEGER NOT NULL DEFAULT 0,   -- only Code label
  instructions TEXT NOT NULL DEFAULT '',    -- self-created label for empty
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
  message_id  INTEGER,                      -- Master report where the work block is just below; NULL = according to created_at
  reported_at INTEGER,                      -- I called the synthesis master.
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
  note        TEXT,                         -- short results, cause blocked or error
  run_seconds INTEGER NOT NULL DEFAULT 0,
  tool_count  INTEGER NOT NULL DEFAULT 0,
  steps_json  TEXT NOT NULL DEFAULT '[]',
  tools_json  TEXT NOT NULL DEFAULT '[]',   -- up to 20 final tools.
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
