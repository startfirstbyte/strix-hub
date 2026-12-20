-- Revisions are immutable: a save that changes the name or instructions inserts a new row.
-- `skills.current_revision_id` points forward at `skill_revisions`. SQLite allows the forward
-- reference, and a new skill is inserted with NULL before its first revision sets the pointer.
CREATE TABLE skills (
  id                  INTEGER PRIMARY KEY,
  current_revision_id INTEGER REFERENCES skill_revisions(id),
  archived_at         INTEGER,
  created_at          INTEGER NOT NULL DEFAULT (unixepoch())
);
CREATE TABLE skill_revisions (
  id           INTEGER PRIMARY KEY,
  skill_id     INTEGER NOT NULL REFERENCES skills(id),
  revision     INTEGER NOT NULL,
  name         TEXT NOT NULL,
  instructions TEXT NOT NULL,
  created_at   INTEGER NOT NULL DEFAULT (unixepoch()),
  UNIQUE (skill_id, revision)
);
