-- Reference documents belong to one immutable skill revision. Content is stored once per hash, so
-- a new revision that keeps a document adds a row here but no second copy.
CREATE TABLE skill_blobs (
  sha256     TEXT PRIMARY KEY,
  content    BLOB NOT NULL,
  size_bytes INTEGER NOT NULL
);
CREATE TABLE skill_revision_files (
  id          INTEGER PRIMARY KEY,
  revision_id INTEGER NOT NULL REFERENCES skill_revisions(id),
  name        TEXT NOT NULL,
  media_type  TEXT NOT NULL,
  size_bytes  INTEGER NOT NULL,
  sha256      TEXT NOT NULL REFERENCES skill_blobs(sha256),
  UNIQUE (revision_id, name COLLATE NOCASE)
);
-- The documents an agent received, whole or in part, during the turn that produced a final reply.
CREATE TABLE message_skill_documents (
  message_id             INTEGER NOT NULL REFERENCES messages(id) ON DELETE CASCADE,
  skill_revision_file_id INTEGER NOT NULL REFERENCES skill_revision_files(id),
  PRIMARY KEY (message_id, skill_revision_file_id)
);
