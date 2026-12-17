CREATE TABLE turn_usage (
  id INTEGER PRIMARY KEY,
  member_id INTEGER NOT NULL REFERENCES members(id) ON DELETE CASCADE,
  room_id INTEGER NOT NULL,
  provider TEXT NOT NULL,
  model TEXT,
  session TEXT,
  status TEXT NOT NULL CHECK (status IN ('running', 'ok', 'error', 'stopped', 'timed_out', 'interrupted')),
  source TEXT NOT NULL,
  input_tokens INTEGER,
  output_tokens INTEGER,
  cache_read_tokens INTEGER,
  cache_write_tokens INTEGER,
  thinking_tokens INTEGER,
  counters TEXT,
  created_at INTEGER NOT NULL DEFAULT (unixepoch())
);
CREATE INDEX idx_turn_usage_member ON turn_usage(member_id, id);
