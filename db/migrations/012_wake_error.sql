-- v11 -> v12: tách "ngủ" và "lỗi đánh thức" cho agent Strix mở (#16). Lượt hỏng không còn
-- đưa agent về 'offline' (dành cho phiên nghe mất kết nối); lỗi lưu ở đây tới lượt chạy được.
ALTER TABLE members ADD COLUMN wake_error TEXT;
ALTER TABLE members ADD COLUMN wake_error_at INTEGER;
