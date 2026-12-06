-- v8 -> v9: thu hồi quy tắc quyền trần của công cụ chạy lệnh hoặc sửa file.
-- Bản v8 cho duyệt `PowerShell` trần, tương đương Bash(*): agent chạy được mọi lệnh,
-- kể cả lệnh nguy hiểm. Chỉ xoá quy tắc kiểu Claude; không đổi lược đồ.

-- Báo vào các phòng còn mở của dự án bị ảnh hưởng, trước khi xoá
INSERT INTO messages(room_id, kind, body)
SELECT rm.id, 'event',
       'Strix đã thu hồi quy tắc quyền quá rộng: ' || group_concat(DISTINCT pr.rule) ||
       '. Quy tắc trần cho phép chạy mọi lệnh; agent sẽ xin lại từng lệnh cụ thể.'
FROM permission_rules pr
JOIN rooms rm ON rm.project_id = pr.project_id AND rm.status = 'open'
WHERE pr.provider = 'claude_code'
  AND pr.rule IN ('PowerShell', 'Bash', 'Edit', 'Write', 'MultiEdit', 'NotebookEdit', '*')
GROUP BY rm.id;

DELETE FROM permission_rules
WHERE provider = 'claude_code'
  AND rule IN ('PowerShell', 'Bash', 'Edit', 'Write', 'MultiEdit', 'NotebookEdit', '*');
