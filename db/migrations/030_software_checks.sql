CREATE TABLE software_task_checks (
  task_id INTEGER PRIMARY KEY REFERENCES tasks(id) ON DELETE CASCADE,
  criteria TEXT NOT NULL,
  evidence TEXT NOT NULL DEFAULT '{}',
  reminded INTEGER NOT NULL DEFAULT 0 CHECK (reminded IN (0, 1)),
  decision TEXT CHECK (decision IN ('user_override', 'self_check'))
);

CREATE TABLE software_reviews (
  task_id INTEGER NOT NULL REFERENCES software_task_checks(task_id) ON DELETE CASCADE,
  round INTEGER NOT NULL CHECK (round IN (1, 2)),
  reviewer_id INTEGER NOT NULL REFERENCES members(id),
  findings TEXT,
  PRIMARY KEY (task_id, round)
);
