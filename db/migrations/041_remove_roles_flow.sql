-- v40 -> v41: remove the roles room flow. Labels is the only flow.
-- Roles rooms are deleted with their members, messages, inbox rows, handoff proposals and
-- other room data through the room cascade. Rows in other tables that referenced roles are
-- cleared, the role columns are dropped, and the legacy tables nothing reads any more are removed.

-- The room cascade removes the members, messages, inbox rows and handoff proposals of each room.
DELETE FROM rooms WHERE flow = 'roles';

-- Role-scoped permission rules are removed rather than widened to the whole project.
DELETE FROM permission_rules WHERE role_id IS NOT NULL;
UPDATE members SET role_id = NULL WHERE role_id IS NOT NULL;
UPDATE messages SET to_role_id = NULL WHERE to_role_id IS NOT NULL;

ALTER TABLE members DROP COLUMN role_id;
ALTER TABLE messages DROP COLUMN role_name;
ALTER TABLE messages DROP COLUMN to_role_id;
ALTER TABLE permission_rules DROP COLUMN role_id;
ALTER TABLE rooms DROP COLUMN writer_member_id;
ALTER TABLE rooms DROP COLUMN flow;

-- Legacy tables. Drop each table before the tables it references.
DROP TRIGGER IF EXISTS project_memory_ai;
DROP TRIGGER IF EXISTS project_memory_ad;
DROP TRIGGER IF EXISTS project_memory_au;
DROP TABLE IF EXISTS project_memory_fts;
DROP TABLE IF EXISTS project_memory;
DROP TABLE IF EXISTS room_notes;
DROP TABLE IF EXISTS digests;
DROP TABLE IF EXISTS approvals;
DROP TABLE IF EXISTS handoffs;
DROP TABLE IF EXISTS roles;
