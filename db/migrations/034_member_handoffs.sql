CREATE TABLE member_handoffs (
  id             INTEGER PRIMARY KEY AUTOINCREMENT,
  member_id      INTEGER NOT NULL UNIQUE REFERENCES members(id) ON DELETE CASCADE,
  text           TEXT NOT NULL,
  through_msg_id INTEGER NOT NULL,
  created_at     INTEGER NOT NULL DEFAULT (unixepoch())
);
