-- Tin kết quả của việc: câu trả lời cuối của lượt làm xong việc. Việc phụ thuộc chỉ trích
-- đúng tin này, không đoán theo tin mới nhất của người làm (#66).
ALTER TABLE tasks ADD COLUMN result_msg_id INTEGER REFERENCES messages(id) ON DELETE SET NULL;
