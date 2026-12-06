-- v9 -> v10: thu hồi quy tắc "luôn cho phép" khớp theo tiền tố có biến thể nguy hiểm
-- (`Bash(git push:*)`, `Bash(rm:*)`, `Bash(git:*)`...). Chúng cho `git push --force`, `rm -rf`
-- chạy không hỏi. Không đổi lược đồ; việc xoá và báo vào phòng do Rust làm
-- (`permissions::revoke_risky_prefix_rules`) vì dùng chung bộ so khớp với lúc duyệt quyền.
SELECT 1;
