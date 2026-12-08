-- v13 -> v14: bỏ thư ký và Memo. Bảng digests, project_memory, room_notes được giữ nguyên
-- (dữ liệu người dùng), chỉ không còn dùng.
UPDATE members SET status = 'removed' WHERE app = 'secretary';
DELETE FROM inbox WHERE delivered_at IS NULL
  AND member_id IN (SELECT id FROM members WHERE app = 'secretary');
UPDATE rooms SET secretary_member_id = NULL;
UPDATE rooms SET writer_member_id = NULL
  WHERE writer_member_id IN (SELECT id FROM members WHERE app = 'secretary');
-- Gỡ mọi tham chiếu tới vai thư ký trước khi xoá vai (permission_rules tự xoá theo).
-- Agent thật từng được gán vai này ở lại phòng, vẫn là người chỉ quan sát.
UPDATE members SET role_id = NULL
  WHERE role_id IN (SELECT id FROM roles WHERE template_id = 'secretary');
UPDATE messages SET to_role_id = NULL
  WHERE to_role_id IN (SELECT id FROM roles WHERE template_id = 'secretary');
DELETE FROM handoffs
  WHERE to_role_id IN (SELECT id FROM roles WHERE template_id = 'secretary');
DELETE FROM roles WHERE template_id = 'secretary';
