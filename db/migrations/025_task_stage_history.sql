CREATE TABLE task_stage_history (
  id      INTEGER PRIMARY KEY,
  task_id INTEGER NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
  stage   TEXT NOT NULL CHECK (stage IN ('clarify','plan','wait','run')),
  reason  TEXT CHECK (
    reason IS NULL OR (stage = 'wait' AND reason IN
      ('dependency','provider_busy','writer_lock','quota','memory','message_batch'))
  ),
  at      INTEGER NOT NULL DEFAULT (CAST(unixepoch('subsec') * 1000 AS INTEGER))
);
CREATE INDEX idx_task_stage_history_task ON task_stage_history(task_id, id);
