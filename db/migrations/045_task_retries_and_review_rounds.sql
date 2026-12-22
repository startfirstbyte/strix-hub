-- v44 -> v45: bounded task retries and extra review rounds (#69).

-- Failed turns in a row for this task. A task that is already failed has no attempt left, so its
-- plan is reported to the Master at the next start.
ALTER TABLE tasks ADD COLUMN turn_failures INTEGER NOT NULL DEFAULT 0;
UPDATE tasks SET turn_failures = 3 WHERE status = 'failed';

-- Review rounds the user allowed after the first two.
ALTER TABLE software_task_checks ADD COLUMN extra_rounds INTEGER NOT NULL DEFAULT 0;

-- Rounds are no longer capped at two, and a reviewer gets one reminder per round. SQLite cannot
-- alter a CHECK. No other table refers to this one.
ALTER TABLE software_reviews RENAME TO software_reviews_v44;
CREATE TABLE software_reviews (
  task_id INTEGER NOT NULL REFERENCES software_task_checks(task_id) ON DELETE CASCADE,
  round INTEGER NOT NULL CHECK (round >= 1),
  reviewer_id INTEGER NOT NULL REFERENCES members(id),
  findings TEXT,
  reminded INTEGER NOT NULL DEFAULT 0 CHECK (reminded IN (0, 1)),
  PRIMARY KEY (task_id, round)
);
INSERT INTO software_reviews(task_id, round, reviewer_id, findings)
  SELECT task_id, round, reviewer_id, findings FROM software_reviews_v44;
DROP TABLE software_reviews_v44;

-- Reviewers that did not submit a review after the reminder.
CREATE TABLE software_review_skips (
  task_id INTEGER NOT NULL REFERENCES software_task_checks(task_id) ON DELETE CASCADE,
  member_id INTEGER NOT NULL REFERENCES members(id) ON DELETE CASCADE,
  PRIMARY KEY (task_id, member_id)
);
