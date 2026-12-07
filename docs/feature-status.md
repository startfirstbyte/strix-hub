# Đối chiếu docs/decisions.md với code (2026-12-05, nay thuộc PR #2, nhánh feat/antigravity-provider)

Cách đọc: **Xong** = có code chạy được; **Một phần** = có nhưng thiếu ý trong quyết định; **Chưa** = không thấy trong code.
Chỉ đối chiếu bằng đọc code, chưa chạy app hay test. Những mục docs ghi "có" mà tôi soát lại thấy khớp thì không liệt kê lại từng dòng (xem cuối file).

## 1. Docs ghi "giao diện", thực tế đã làm xong (nên sửa cột Bản thành "có")

| Tính năng | Trạng thái | File |
|---|---|---|
| Bảng màu Sương sớm / Sương đêm, Be Vietnam Pro, JetBrains Mono | Xong (theo `prefers-color-scheme`, chưa có nút chọn tay) | src/styles.css |
| UI tiếng Anh, nút icon, "N agents" cạnh tên phòng | Xong | src/components/workspace/Room.tsx:54 |
| Tab Chat / Memo; Chat có bản tin + trả lời thư ký xen tin agent, tin bạn bên phải | Xong | Room.tsx:82, Chat.tsx |
| Memo: "You accepted", trí nhớ đề xuất, Files | Xong (chưa thấy mục riêng "trao đổi giữa agent") | Memo.tsx |
| Thẻ file trong Chat, xem markdown Preview/Source, ảnh có zoom | Xong | Chat.tsx:128, inspector/FileViewer.tsx |
| Canvas bảng bên phải, thu chat, nút mở trên header, phóng to, đóng | Xong | Room.tsx:47,66,93; Canvas.tsx |
| Thanh canvas: chọn page, All/One, mở thư mục, Select/Pan/Comment, Shift+1, Ask Designer, zoom | Xong; nút "chạy thử" riêng (Run/Stop) trên thanh canvas, Select chỉ chọn artboard cho Run (#26) | Canvas.tsx |
| Nút nhánh có chấm màu PR, popover Environment (thư mục, nhánh, Instructions, Memory, Secretary, Context, Agents, Changes, gắn PR tay) | Xong | Room.tsx:15-64, inspector/EnvPopover.tsx |
| Iframe artboard `sandbox="allow-scripts"` | Xong | Canvas.tsx:141 |

## 2. Một phần

| Tính năng | Thiếu gì | File |
|---|---|---|
| Ô tạo phòng: menu thư mục "tìm, gần đây, mở thư mục" | Có đủ (#26): ô tìm lọc thư mục gần đây (localStorage, tối đa 6) theo tên hoặc đường dẫn, và mở thư mục | workspace/Lobby.tsx |
| Giao diện ↔ Hub bằng lệnh và sự kiện Tauri | Chỉ có lệnh `api`; **không có sự kiện**, UI poll 2–8 s (docs đã ghi rõ) | src-tauri/src/lib.rs, src/stores/poll.ts |
| Hub ghi cấu hình MCP của app | Antigravity tự ghi; Claude Code chỉ **in lệnh** qua `strix setup` / màn Connections | agents.rs:261, Connections.tsx |
| Chế độ Duyệt/Tự động | Chỉ duyệt **giao việc**; **chưa có danh sách thao tác nguy hiểm** và dải duyệt cho nó | hub.rs (handoff) |
| Mỗi phòng một thành viên ghi file | Có (#17): chọn người ghi thì agent Strix mở khác chỉ sửa được trong `.strix/` (qua Hub hoặc chặn công cụ sửa file); Antigravity và agent cửa sổ chỉ được dặn | permissions.rs `in_strix_dir`, agents.rs `can_write` |
| Gom tin 20–30 s rồi đánh thức | Thư ký gom 20 s; agent gom tin của agent khác 20 s, tin người dùng/Hub chạy ngay (#16) | runner.rs:54, agents.rs `AGENT_BATCH_SECS` |
| Trạng thái thành viên (đang làm, đang nghe, ngủ, mất kết nối, đã thoát, lỗi đánh thức) | Có đủ: agent Strix mở ngủ giữa lượt, lượt hỏng ghi `wake_error` ("Wake failed") thay vì offline (#16) | Members.tsx, agents.rs `finish_agent_turn` |
| Ba cách xử lý mất kết nối | Có đủ: thay phiên bằng lời mời, cho rời, Resume mở lại phiên cũ (agent Strix mở chạy tiếp phiên; agent cửa sổ nhận lời nhắn vào lại bằng `member_key`), Restart phiên mới (#19) | Members.tsx, agents.rs `resume_agent` |
| Thư ký nối lại / thay phiên agent mất kết nối | Có (#18), theo yêu cầu của người dùng: `hub_reconnect` mở lại agent Strix mở hoặc mở agent cùng vai thay agent cửa sổ đã mất kết nối; tự thấy thì chỉ báo trong bản tin | hub.rs `reconnect_for_user`, runner.rs |
| Dọn dữ liệu | Dọn dòng inbox đã giao sau 14 ngày, yêu cầu quyền sau 90 ngày (lúc khởi động rồi mỗi 6 giờ); Hub chưa lưu log ra file | hub.rs `sweep_old_data`, runner.rs `presence_loop` |
| Thư ký | Chỉ Claude Code (haiku); **chưa có Gemini/API key** | runner.rs |
| Vai: thêm từ thư viện | Có vai mẫu, sửa và thêm vai tự viết; **chưa có thư viện vai** để chọn thêm | Roles.tsx, agents.rs:583 |

## 3. Chưa có

| Tính năng | Ghi chú |
|---|---|
| Xuất trí nhớ dự án ra `.strix/context.md` | Có: ghi khi trí nhớ đổi và lúc Hub khởi động, không ghi đè file sửa tay | context.rs |
| Phiên quá lớn → mở phiên mới với gói bối cảnh thay vì `--resume` | Không thấy đo cỡ phiên trong agents.rs |
| Phiên cửa sổ quá 15 phút không gọi → gợi ý đóng, chuyển sang ngủ | Có (#20): `hub_wait` bảo ngừng nghe, thành viên ngủ (hub.rs `sleep_if_idle`) |
| Job Object Windows (trần RAM, tắt Hub tắt hết tiến trình con) | Không có (bước 3 còn lại) |
| RAM trống < 15% → tạm dừng đánh thức | Không có |
| Ghim phòng, mục Gần đây, danh sách Dự án ở menu trái (bước 4) | Có (#28): navigator/Nav.tsx, `POST /api/rooms/{code}/pin` |
| Ký số bộ cài (bước 5) | Chỉ có cấu hình NSIS/MSI |
| `agy -p` treo khi không có terminal | Đã đặt `--print-timeout`; chưa kiểm tra trên Windows, chưa có ConPTY |

## 4. Docs ghi "có", soát lại khớp code

MCP Streamable HTTP 127.0.0.1:7777, token + chặn `Origin`, `member_key`, vào lại phòng; Claude `-p/--resume/--strict-mcp-config`, agy `--conversation`; tối đa 3 lượt agent / 2 lượt thư ký, lượt 20 phút, backoff 1→15 phút (agents.rs:31-35,849); tin ≤1.500 token, ngân sách bối cảnh 8.000 (hub.rs:24-26); giới hạn tin mỗi giờ (hub.rs:953); mất kết nối sau 120 s (hub.rs:30); git mỗi 10 s, PR mỗi 2 phút (watch.rs); đính kèm, `.strix/.gitignore`, 25 MB; canvas dò 10 s; Roles, popup chọn vai, Restart/Remove agent; thư ký bật/tắt, giao việc theo request_id.

## Việc đề xuất

1. Sửa cột "Bản" trong docs/decisions.md theo mục 1 (đổi "giao diện" thành "có") và ghi chú phần thiếu ở mục 2. Việc nhỏ, Architect hoặc Coder làm được.
2. Ưu tiên làm tiếp (theo tác động): gom tin cho agent và trạng thái "lỗi đánh thức", ép một người ghi file, Job Object và canh RAM, `.strix/context.md`.
