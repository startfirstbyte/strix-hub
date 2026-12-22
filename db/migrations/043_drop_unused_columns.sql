-- v42 -> v43: drop unused legacy columns and the unused app_connections table (#63).
-- Members that were observers in older databases are marked removed before dropping the
-- observer column so they cannot silently become active participants.

UPDATE rooms
SET master_member_id = NULL
WHERE master_member_id IN (SELECT id FROM members WHERE observer = 1);

UPDATE members
SET status = 'removed'
WHERE observer = 1;

ALTER TABLE members DROP COLUMN slept_at;
ALTER TABLE members DROP COLUMN idle_since;
ALTER TABLE members DROP COLUMN observer;
ALTER TABLE members DROP COLUMN memory_seen_version;
ALTER TABLE members DROP COLUMN turn_window_at;
ALTER TABLE members DROP COLUMN turns_in_window;
ALTER TABLE members DROP COLUMN joined_at;
ALTER TABLE members DROP COLUMN wake_mode;
ALTER TABLE members DROP COLUMN wake_error_at;

ALTER TABLE projects DROP COLUMN collapsed;
ALTER TABLE projects DROP COLUMN memory_file_hash;
ALTER TABLE projects DROP COLUMN memory_version;

ALTER TABLE rooms DROP COLUMN max_members;
ALTER TABLE rooms DROP COLUMN plan_follow_up_required;
ALTER TABLE rooms DROP COLUMN closed_at;
ALTER TABLE rooms DROP COLUMN summary;
ALTER TABLE rooms DROP COLUMN summary_upto_msg_id;
ALTER TABLE rooms DROP COLUMN summary_version;
ALTER TABLE rooms DROP COLUMN secretary_member_id;

DROP TABLE IF EXISTS app_connections;
