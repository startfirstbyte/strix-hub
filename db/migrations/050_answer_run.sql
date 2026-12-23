ALTER TABLE messages ADD COLUMN from_answer_run INTEGER NOT NULL DEFAULT 0 CHECK (from_answer_run IN (0, 1));
