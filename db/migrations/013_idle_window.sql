-- v12 -> v13: phiên cửa sổ nghe quá 15 phút không có việc thì chuyển sang ngủ (#20).
ALTER TABLE members ADD COLUMN idle_since INTEGER;
ALTER TABLE members ADD COLUMN slept_at INTEGER;
