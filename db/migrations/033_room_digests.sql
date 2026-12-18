CREATE TABLE room_digests (
  room_id        INTEGER PRIMARY KEY REFERENCES rooms(id) ON DELETE CASCADE,
  decisions      TEXT NOT NULL,
  through_msg_id INTEGER NOT NULL,
  updated_by     INTEGER REFERENCES members(id) ON DELETE SET NULL,
  updated_at     INTEGER NOT NULL DEFAULT (unixepoch())
);
