-- v16 -> v17: bỏ luồng "phiên cửa sổ vào phòng bằng link mời (hub_join)". Chỉ còn agent do
-- Strix mở (launched_by_hub = 1). Thành viên cửa sổ cũ rời phòng; trỏ của phòng không còn
-- trỏ tới họ; tin chưa giao bị bỏ; token thay phiên (replace:*) không còn dùng.
UPDATE rooms SET writer_member_id = NULL
  WHERE writer_member_id IN (SELECT id FROM members WHERE launched_by_hub = 0);
UPDATE rooms SET master_member_id = (SELECT MIN(m.id) FROM members m WHERE m.room_id = rooms.id
                                     AND m.launched_by_hub = 1 AND m.status != 'removed')
  WHERE master_member_id IN (SELECT id FROM members WHERE launched_by_hub = 0);
DELETE FROM inbox WHERE delivered_at IS NULL
  AND member_id IN (SELECT id FROM members WHERE launched_by_hub = 0);
UPDATE members SET status = 'removed' WHERE launched_by_hub = 0 AND status != 'removed';
DELETE FROM settings WHERE key LIKE 'replace:%';
