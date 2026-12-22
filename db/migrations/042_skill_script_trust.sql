-- Skill scripts the user always allows in a project. A changed script has another hash and asks again.
CREATE TABLE skill_script_trusts (
  id          INTEGER PRIMARY KEY,
  project_id  INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
  skill_id    INTEGER NOT NULL REFERENCES skills(id),
  script_name TEXT NOT NULL,
  sha256      TEXT NOT NULL,
  created_at  INTEGER NOT NULL DEFAULT (unixepoch()),
  UNIQUE (project_id, skill_id, script_name, sha256)
);
