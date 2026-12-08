-- v14 -> v15: vai Master, nhận diện bằng template_id. Người dùng đã tự tạo vai tên "Master"
-- thì vai đó thành Master (giữ hướng dẫn của họ); chưa có thì seed_roles thêm vai mẫu.
UPDATE roles SET template_id = 'master'
 WHERE id = (SELECT id FROM roles WHERE template_id IS NULL AND lower(name) = 'master' ORDER BY id LIMIT 1)
   AND NOT EXISTS (SELECT 1 FROM roles WHERE template_id = 'master');
