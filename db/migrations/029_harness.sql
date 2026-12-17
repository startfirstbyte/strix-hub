ALTER TABLE tasks ADD COLUMN step_id TEXT;

CREATE TABLE plan_harness (
  plan_id         INTEGER PRIMARY KEY REFERENCES plans(id) ON DELETE CASCADE,
  profile_id      TEXT NOT NULL,
  profile_version INTEGER NOT NULL,
  profile_json     TEXT NOT NULL
);

CREATE TABLE plan_gate_versions (
  plan_id INTEGER NOT NULL REFERENCES plan_harness(plan_id) ON DELETE CASCADE,
  gate_id TEXT NOT NULL,
  version INTEGER NOT NULL,
  PRIMARY KEY (plan_id, gate_id)
);

CREATE TABLE harness_completions (
  task_id       INTEGER PRIMARY KEY REFERENCES tasks(id) ON DELETE CASCADE,
  note          TEXT,
  result_msg_id INTEGER REFERENCES messages(id) ON DELETE SET NULL
);

CREATE TABLE task_gate_state (
  task_id    INTEGER NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
  gate_id    TEXT NOT NULL,
  result     TEXT NOT NULL CHECK (result IN ('pass','wait','reject')),
  wait_since INTEGER,
  deadline   INTEGER,
  resolution TEXT CHECK (resolution IN ('ask_user','allow_self_check','version_mismatch')),
  approved   INTEGER NOT NULL DEFAULT 0 CHECK (approved IN (0, 1)),
  PRIMARY KEY (task_id, gate_id)
);
