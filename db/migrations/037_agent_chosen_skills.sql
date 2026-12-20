-- A skill is off until the user turns it on, and an agent can load only skills that are on.
-- A revision carries a "When to use" description so a save that changes it inserts a new row too.
-- `message_skills` records which revision an agent loaded for the final reply of a turn.
ALTER TABLE skills ADD COLUMN enabled INTEGER NOT NULL DEFAULT 0 CHECK (enabled IN (0, 1));
ALTER TABLE skill_revisions ADD COLUMN description TEXT NOT NULL DEFAULT '';
CREATE TABLE message_skills (
  message_id        INTEGER NOT NULL REFERENCES messages(id) ON DELETE CASCADE,
  skill_revision_id INTEGER NOT NULL REFERENCES skill_revisions(id),
  PRIMARY KEY (message_id, skill_revision_id)
);
