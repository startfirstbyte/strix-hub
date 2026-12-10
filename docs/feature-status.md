# Đối chiếu docs/decisions.md với code (2026-12-09)

Cách đọc: **Xong** = có code chạy được; **Một phần** = có nhưng thiếu ý trong quyết định; **Chưa** = không thấy trong code.
Chỉ đối chiếu bằng đọc code, chưa chạy app hay test.

### Bổ sung Codex (2026-12-10)

Đã có provider `codex`: tìm CLI, đăng nhập qua PTY, trạng thái đăng nhập, chạy `exec --json`, nối đúng thread bằng `exec resume`, lưu phản hồi và hoạt động công cụ, chọn model/effort, Master và nhãn, cấu hình MCP cho agent Strix mở hoặc phiên mời bên ngoài. Phòng dùng nhãn hỗ trợ tối đa ba provider.

Codex giữ sandbox `workspace-write` cho agent có quyền ghi và `read-only` cho agent còn lại, trong cả Review và Auto. Chưa tích hợp thẻ duyệt quyền Strix với sandbox Codex; yêu cầu quyền này trả lỗi giải thích thay vì tạo thẻ không có tác dụng. Có kiểm thử CLI giả lập cho chạy/nối phiên và kiểm thử phòng ba provider; chưa chạy lượt với dịch vụ Codex thật.

## 1. Docs ghi "giao diện"

Không còn dòng nào. Bảng màu, UI tiếng Anh, Chat, xem file, canvas và popover Environment đều đã có; cột "Bản" đã được sửa.

## 2. Một phần

| Tính năng | Thiếu gì | File |
|---|---|---|
| Chế độ Duyệt/Tự động | Chế độ Tự động chưa ép danh sách nguy hiểm của Strix: Claude dùng `--permission-mode auto`, Antigravity chạy `--dangerously-skip-permissions` | agents.rs `build_command` |
| Duyệt quyền với Antigravity | Không hỏi được trong lượt, không có Always theo vai, quy tắc Bash chuyển sang rộng hơn lệnh gốc; Strix chưa đọc `denied_actions` | agents.rs, permissions.rs |
| Quyền sửa code (một người ghi ở `roles` / nhãn `Code` ở `labels`) | Antigravity và agent cửa sổ chỉ được dặn; lệnh shell ghi file không bị chặn bằng máy | agents.rs `writer_hint`, permissions.rs `write_policy` |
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

### Luồng phòng dùng nhãn và kế hoạch công việc (#63)

| Phần | Trạng thái | Thành phần đã triển khai |
|---|---|---|
| Hub & DB (`SCHEMA_VERSION = 16`) | **Xong** | `db.rs` & `016_labels_tasks.sql` (`rooms.flow`, `rooms.master_member_id`, `labels`, `member_labels`, `plans`, `tasks`, `task_deps`, `messages.task_id`), `tasks.rs` (`hub_tasks`, `hub_task_update`, điều phối theo phụ thuộc, báo Master qua `plans.reported_at`), `permissions.rs` (`write_policy` kiểm tra nhãn `Code`), `agents.rs` (tuần tự hoá lượt `Code` cùng phòng trong `agent_loop`, `SaveTaskActivityGuard` lưu activity vào `tasks` ở `run_spawned`), `hub.rs` & `api.rs` (`GET /room-defaults`, `GET/POST /labels`, `POST /members/{id}/labels`, `POST /rooms/{code}/master`, `GET /rooms/{code}/tasks`, `POST /tasks/{id}`, tự đổi tên `"New room"` theo tin đầu) |
| Giao diện desktop (`src/`) | **Xong** | `Lobby.tsx` (`New room` chọn thư mục, mặc định `review`, `GET /room-defaults`), `LabelPicker.tsx`, `ProvidersDialog.tsx` (tối đa 1 thành viên hoạt động/provider, nhãn, model/effort, Master, Resume/Restart/Replace/Remove/Invite), `TaskBlock` (thu gọn mặc định, gom tin theo `task_id`, `Retry`/`Mark done`/`Cancel`), `Room.tsx` & `Chat.tsx` hỗ trợ song song phòng `roles` cũ và `labels` mới |
| CLI (`crates/hub/src/main.rs`) | **Xong** | `strix labels`, `strix label <id> ...`, `strix master <mã> <id>`, `strix tasks <mã>` |

### Kiểm tra thủ công còn lại

- Chưa chạy kiểm tra đầu-cuối (end-to-end) trực tiếp trong ứng dụng desktop với binary `claude` và `agy` thật trong lượt tự động này (các thay đổi mới kiểm bằng code/unit & integration test).

## Việc đề xuất

1. Chạy thử đầu-cuối luồng `#63` trong ứng dụng desktop với `claude` và `agy` thật (`New room` → `hub_tasks` → `TaskBlock` → `SaveTaskActivityGuard` → `ProvidersDialog`).
2. Làm tiếp issue còn mở: #29 (ký số bộ cài).
3. Quyết định có ép danh sách nguy hiểm ở chế độ Tự động hay sửa lại câu chữ của quyết định.
