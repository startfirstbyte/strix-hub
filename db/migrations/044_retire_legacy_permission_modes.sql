-- v43 -> v44: retire the Manual and Accept edits permission modes (#64).
-- Their rooms move to Auto, and the column CHECK is narrowed to Auto. SQLite cannot alter a CHECK,
-- so the column is replaced; this does not rebuild the table.

ALTER TABLE rooms ADD COLUMN permission_mode_v44 TEXT CHECK (permission_mode_v44 IN ('auto'));
UPDATE rooms SET permission_mode_v44 = 'auto' WHERE permission_mode IS NOT NULL;
ALTER TABLE rooms DROP COLUMN permission_mode;
ALTER TABLE rooms RENAME COLUMN permission_mode_v44 TO permission_mode;

-- Sessions opened by the removed isolated Antigravity worker cannot be resumed. Start them fresh,
-- as `start_fresh_session` does. A saved handoff stays for the new session to read.
UPDATE members
SET cli_session_id = NULL, session_tokens = 0, summary_seen_version = -1, read_upto_msg_id = NULL
WHERE cli_session_id LIKE 'isolated:%';
