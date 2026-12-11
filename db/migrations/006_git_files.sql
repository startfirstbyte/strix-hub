-- v5 -> v6: attachments, git branches and PR of the room

ALTER TABLE members ADD COLUMN git_branch TEXT;  -- branch in the worktree, the Hub reads itself.

-- File agent sent to the room (hub_attach)
CREATE TABLE attachments (
  id          INTEGER PRIMARY KEY,
  room_id     INTEGER NOT NULL REFERENCES rooms(id) ON DELETE CASCADE,
  message_id  INTEGER REFERENCES messages(id) ON DELETE SET NULL,
  member_id   INTEGER REFERENCES members(id) ON DELETE SET NULL,
  path        TEXT NOT NULL,                -- relative to the project folder, the '/' mark
  name        TEXT NOT NULL,
  mime        TEXT NOT NULL,
  bytes       INTEGER NOT NULL,
  sha256      TEXT NOT NULL,
  note        TEXT,
  created_at  INTEGER NOT NULL DEFAULT (unixepoch())
);
CREATE INDEX idx_attachments_room ON attachments(room_id, id);

-- The git status of the project directory, read by the Hub every 10 seconds while the room is running
CREATE TABLE room_git (
  room_id     INTEGER PRIMARY KEY REFERENCES rooms(id) ON DELETE CASCADE,
  branch      TEXT,
  upstream    TEXT,
  ahead       INTEGER NOT NULL DEFAULT 0,
  behind      INTEGER NOT NULL DEFAULT 0,
  dirty       INTEGER NOT NULL DEFAULT 0,  -- The file number is being fixed.
  repo        TEXT,                        -- owner/name from remote origin on GitHub
  checked_at  INTEGER NOT NULL DEFAULT (unixepoch())
);

-- PR attached to the room (by branch, agent mentioned, or user attached)
CREATE TABLE room_prs (
  room_id     INTEGER NOT NULL REFERENCES rooms(id) ON DELETE CASCADE,
  repo        TEXT NOT NULL,
  number      INTEGER NOT NULL,
  linked_by   TEXT NOT NULL CHECK (linked_by IN ('branch','agent','user')),
  title       TEXT NOT NULL DEFAULT '',
  url         TEXT NOT NULL DEFAULT '',
  state       TEXT NOT NULL DEFAULT 'unknown',  -- open, draft, merged, closed, unknown
  checks      TEXT NOT NULL DEFAULT 'none',     -- pass, fail, pending, none
  failing     TEXT NOT NULL DEFAULT '',         -- The name of the checks, the error, the spacing.
  review      TEXT NOT NULL DEFAULT '',         -- approved, changes_requested, review_required, ''
  conflict    INTEGER NOT NULL DEFAULT 0,
  additions   INTEGER NOT NULL DEFAULT 0,
  deletions   INTEGER NOT NULL DEFAULT 0,
  comments    INTEGER NOT NULL DEFAULT 0,
  checked_at  INTEGER,
  PRIMARY KEY (room_id, repo, number)
);
