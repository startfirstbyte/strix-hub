-- v16 -> v17: bỏ luồng "phiên cửa sổ vào phòng bằng link mời (hub_join)". Chỉ còn agent do
-- Strix mở (launched_by_hub = 1).
-- Việc cho thành viên cửa sổ cũ rời phòng (đánh dấu removed, trỏ Master/writer, huỷ việc,
-- sự kiện phòng) nằm ở hub::remove_window_members, gọi từ db::prepare ngay sau tệp này.
-- Ở đây chỉ còn phần thuần SQL: token thay phiên (replace:*) không còn dùng, và mốc
-- ngủ/rảnh của thành viên bị xoá để vòng agent tính lại.
DELETE FROM settings WHERE key LIKE 'replace:%';
UPDATE members SET slept_at = NULL, idle_since = NULL;
