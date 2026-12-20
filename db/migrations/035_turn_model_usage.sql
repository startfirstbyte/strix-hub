CREATE TABLE turn_model_usage (
  turn_id INTEGER NOT NULL REFERENCES turn_usage(id) ON DELETE CASCADE,
  model TEXT NOT NULL,
  input_tokens INTEGER,
  output_tokens INTEGER,
  cache_read_tokens INTEGER,
  cache_write_tokens INTEGER,
  thinking_tokens INTEGER,
  cost_usd REAL,
  PRIMARY KEY (turn_id, model)
);
CREATE INDEX idx_turn_usage_room ON turn_usage(room_id);
