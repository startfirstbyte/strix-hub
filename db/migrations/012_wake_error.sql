-- v11 -> v12: separate "sleep" and "wake up" for the Strix agent open (#16). The slip no longer
-- brings the agent to 'offline' (for the disconnected listening session); the save error here is run in turn.
ALTER TABLE members ADD COLUMN wake_error TEXT;
ALTER TABLE members ADD COLUMN wake_error_at INTEGER;
