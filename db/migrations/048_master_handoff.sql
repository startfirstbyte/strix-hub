ALTER TABLE members ADD COLUMN exhausted_until INTEGER;

CREATE TABLE IF NOT EXISTS attempted_requests (
  message_id INTEGER PRIMARY KEY REFERENCES messages(id) ON DELETE CASCADE,
  plan_id    INTEGER REFERENCES plans(id) ON DELETE SET NULL
);
