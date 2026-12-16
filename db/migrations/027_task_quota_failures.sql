CREATE TABLE IF NOT EXISTS task_quota_failures (
  task_id         INTEGER NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
  member_id       INTEGER NOT NULL REFERENCES members(id) ON DELETE CASCADE,
  unknown_resets  INTEGER NOT NULL CHECK (unknown_resets BETWEEN 0 AND 2),
  PRIMARY KEY (task_id, member_id)
);
