-- v13 -> v14: delete the secretary and Memo. The digests,
-- project_memory, room_notes are kept intact (user data), only no longer used.
UPDATE members SET status = 'removed' WHERE app = 'secretary';
DELETE FROM inbox WHERE delivered_at IS NULL
  AND member_id IN (SELECT id FROM members WHERE app = 'secretary');
UPDATE rooms SET secretary_member_id = NULL;
UPDATE rooms SET writer_member_id = NULL
  WHERE writer_member_id IN (SELECT id FROM members WHERE app = 'secretary');
-- Put all references to the secretary's role before deleting the role (permission_rules automatically deletes).
-- The real agent who was assigned this role stayed in the room, still just an observer.
UPDATE members SET role_id = NULL
  WHERE role_id IN (SELECT id FROM roles WHERE template_id = 'secretary');
UPDATE messages SET to_role_id = NULL
  WHERE to_role_id IN (SELECT id FROM roles WHERE template_id = 'secretary');
DELETE FROM handoffs
  WHERE to_role_id IN (SELECT id FROM roles WHERE template_id = 'secretary');
DELETE FROM roles WHERE template_id = 'secretary';
