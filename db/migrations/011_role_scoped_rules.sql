-- v10 -> v11: quy tắc "luôn cho phép" theo vai (#12). role_id NULL = cả dự án như trước;
-- có giá trị = chỉ agent đang giữ vai đó. Xoá vai thì xoá luôn quy tắc của vai, không để
-- nó rộng ra thành quy tắc cả dự án.
ALTER TABLE permission_rules ADD COLUMN role_id INTEGER REFERENCES roles(id) ON DELETE CASCADE;
