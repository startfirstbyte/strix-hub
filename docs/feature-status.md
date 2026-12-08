# Đối chiếu docs/decisions.md với code (2026-12-08)

Cách đọc: **Xong** = có code chạy được; **Một phần** = có nhưng thiếu ý trong quyết định; **Chưa** = không thấy trong code.
Chỉ đối chiếu bằng đọc code, chưa chạy app hay test.

## 1. Docs ghi "giao diện"

Không còn dòng nào. Bảng màu, UI tiếng Anh, Chat, xem file, canvas và popover Environment đều đã có; cột "Bản" đã được sửa.

## 2. Một phần

| Tính năng | Thiếu gì | File |
|---|---|---|
| Chế độ Duyệt/Tự động | Chế độ Tự động chưa ép danh sách nguy hiểm của Strix: Claude dùng `--permission-mode auto`, Antigravity chạy `--dangerously-skip-permissions` | agents.rs `build_command` |
| Duyệt quyền với Antigravity | Không hỏi được trong lượt, không có Always theo vai, quy tắc Bash chuyển sang rộng hơn lệnh gốc; Strix chưa đọc `denied_actions` | agents.rs, permissions.rs |
| Một thành viên ghi file | Antigravity và agent cửa sổ chỉ được dặn; lệnh shell ghi file không bị chặn bằng máy | agents.rs `writer_hint` |
| Phiên quá lớn → phiên mới | Antigravity không báo cỡ phiên nên chỉ ước lượng theo số lượt | agents.rs |
| Giao diện ↔ Hub | Chỉ có lệnh Tauri, chưa có sự kiện; UI hỏi lại định kỳ | src-tauri/src/lib.rs, src/stores/poll.ts |
| Comment trên canvas | Gửi toạ độ, chưa kèm selector | Canvas.tsx |
| Dọn dữ liệu | Dọn inbox đã giao sau 14 ngày và yêu cầu quyền sau 90 ngày; Hub chưa lưu log ra file | hub.rs `sweep_old_data` |

## 3. Chưa có

| Tính năng | Ghi chú |
|---|---|
| Ký số bộ cài (bước 5) | Chỉ có cấu hình NSIS/MSI (#29) |

## 4. Docs ghi "có", soát lại khớp code

Các mục từng thiếu ở bản đối chiếu trước nay đã có: thư viện vai (role_library.rs), một người ghi file (hub.rs `set_writer`), gom tin cho agent (agents.rs `AGENT_BATCH_SECS`), phiên quá lớn (agents.rs), Resume (agents.rs `resume_agent`), phiên cửa sổ rảnh 15 phút (hub.rs `sleep_if_idle`), Job Object (proctree.rs), canh RAM (memguard.rs), duyệt quyền (permissions.rs), ghim/Gần đây/Dự án (navigator/Nav.tsx), nút Run và ô tìm thư mục (Canvas.tsx, Lobby.tsx), nút khai báo strix cho Claude Code (claude_mcp.rs, Connections.tsx).

Thư ký và Memo (gồm trí nhớ dự án và `.strix/context.md`) đã bỏ hẳn ngày 2026-12-08, không còn trong danh sách đối chiếu.

Vai Master (mỗi phòng một), định tuyến tin không `@` tới Master và tự đăng câu trả lời cuối của agent Strix mở đã có trong code (hub.rs `check_single_master`, `post_turn_reply`; agents.rs `final_reply`); chưa chạy thử với Claude và `agy` thật.

## Việc đề xuất

1. Làm tiếp issue còn mở: #29 (ký số bộ cài).
2. Quyết định có ép danh sách nguy hiểm ở chế độ Tự động hay sửa lại câu chữ của quyết định.
