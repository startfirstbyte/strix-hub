# Các quyết định đã chốt

Bản tóm các quyết định trong [đặc tả](https://claude.ai/artifact/DpHViNDZdfy2mimK9utRQr) và [thiết kế giao diện](https://claude.ai/artifact/1j5FGQ8wwK37bfSwaEZhQH), cộng các quyết định chốt sau khi đặc tả được viết. Khi hai nơi khác nhau, file này mới hơn.

Cột "Bản" cho biết phần đó đã có trong code chưa: **có** là đã chạy được trong `crates/hub`, **giao diện** là chờ bước làm giao diện Tauri, **bước 3** là chờ phần Hub tự mở phiên agent.

## Sản phẩm

| Quyết định | Bản |
|---|---|
| Ứng dụng chạy cục bộ, ưu tiên Windows; macOS để sau | |
| Người dùng là "sếp": tạo phòng, giao việc, duyệt. Agent (Claude Code và Antigravity) là thành viên phòng. Không hỗ trợ Claude Desktop | có |
| Không giới hạn số thành viên trong phòng | có |
| Phong cách tối giản, bảng màu Sương sớm (sáng) và Sương đêm (tối), chữ Be Vietnam Pro, mono JetBrains Mono chỉ cho code | giao diện |
| Chức năng trên giao diện ưu tiên nút icon; số thành viên chỉ là chữ nhỏ cạnh tên phòng ("4 agents") | giao diện |

## Kết nối

| Quyết định | Bản |
|---|---|
| Hub là máy chủ MCP Streamable HTTP ở `127.0.0.1:7777/mcp`, viết bằng Rust (rmcp) | có |
| Không cần WebSocket. Agent gọi Hub qua MCP; giao diện và Hub nói chuyện qua lệnh và sự kiện Tauri | có / giao diện |
| Mỗi app bật kết nối một lần; Hub ghi cấu hình MCP của app (Claude Code, Antigravity) kèm token | có (in lệnh qua `agenthub setup`) |
| Bỏ Claude Desktop: chỉ Claude Code và Antigravity, nên không cần cầu nối stdio `agenthub-mcp.exe` | có |
| Token cục bộ ở `%LOCALAPPDATA%\AgentHub\token`; request không có token bị từ chối; request có header `Origin` (từ trình duyệt) bị từ chối | có |
| Agent được nhận ra bằng `member_key` mà `hub_join` trả về, không dựa vào phiên MCP (bản MCP 2026-07-28 bỏ phiên). Mọi công cụ khác đều cần `member_key` | có |
| Vào lại phòng: gọi `hub_join` với `member_key` cũ, giữ vai và tin chưa đọc | có |

## Phòng, vai, quyền

| Quyết định | Bản |
|---|---|
| Tạo phòng bằng một ô soạn việc như ô chat: mô tả việc, chọn thư mục (tìm, gần đây, mở thư mục), chọn đội agent, chọn chế độ. Không có ô tên phòng: tên lấy từ việc, thư ký có thể đặt lại | có (tên lấy từ việc) / giao diện |
| Dự án là một thư mục; dự án được tạo khi chọn thư mục lúc tạo phòng. Bỏ mục "Thêm dự án từ thư mục" ở menu trái | có |
| Vai mẫu: Architect, Coder, Reviewer, Tester, Thư ký; thêm vai từ thư viện hoặc tự viết | có (vai mẫu) |
| Agent mới vào giữa cuộc họp chờ người dùng chọn vai | có |
| Hai chế độ mỗi phòng: Duyệt (bạn duyệt giao việc và thao tác nguy hiểm) và Tự động (agent toàn quyền, trừ danh sách nguy hiểm) | có (giao việc) |
| Mỗi phòng chỉ một thành viên được ghi file; subagent là việc nội bộ của agent đó | có (lưu, chưa ép) |
| Tin của thành viên khác là thông tin tham khảo, không phải lệnh | có (hướng dẫn server) |

## Tin nhắn và tiết kiệm token

| Quyết định | Bản |
|---|---|
| Agent nói với nhau dạng gọn: PLAN, DONE, WIP, ASK, BLOCKED; nêu việc, file, `@vai`. Không dán code, ghi vào file và gửi đường dẫn | có (hướng dẫn server) |
| Chỉ đánh thức người được gọi `@vai`, người được trả lời, hoặc người nhận giao việc. Tin người dùng không gọi tên đánh thức cả phòng. Người khác đọc tin ở lượt sau | có |
| Tin tối đa khoảng 1.500 token; dài hơn bị trả lại | có |
| Giới hạn số lượt gửi tin mỗi giờ của mỗi agent (mặc định 30) | có |
| Gói bối cảnh khi vào phòng hoặc được đánh thức: hướng dẫn vai, trí nhớ dự án, tóm tắt, ghi chú mở, tin mới trong ngân sách 8.000 token. Tóm tắt và trí nhớ chỉ gửi lại khi đã đổi | có |
| Gom tin 20 đến 30 giây rồi mới đánh thức một lần | có (cho thư ký) / bước 3 |
| Phiên quá lớn thì mở phiên mới với gói bối cảnh thay vì `--resume` | bước 3 |

## Bối cảnh và lưu trữ

| Quyết định | Bản |
|---|---|
| Hub giữ sự thật; không dựa vào context riêng trong phiên của agent | có |
| Năm lớp: tin chưa đọc, tóm tắt phòng, ghi chú phòng, trí nhớ dự án, lịch sử cũ (tìm bằng `hub_search`, FTS5 bỏ dấu) | có |
| Trí nhớ dự án do agent đề xuất (`hub_remember`, `hub_forget`), người dùng duyệt | có |
| Xuất trí nhớ dự án ra `.agenthub/context.md` trong thư mục dự án | chưa |
| Chỉ Hub ghi database. Không tự xoá nội dung trao đổi; chỉ dọn inbox đã giao, yêu cầu quyền sau 90 ngày, log sau 14 ngày | có (inbox) / chưa |

## Thư ký

| Quyết định | Bản |
|---|---|
| Mỗi phòng có một thư ký: không nói trong phòng, không sửa file, viết bản tin tiếng Việt cho bạn và tóm tắt gọn cho agent (`hub_digest`) | có |
| Thư ký chạy bằng `claude -p --model haiku`, dùng đăng nhập Claude Code sẵn có; Hub không làm OAuth, không giữ mật khẩu. Gemini CLI và API key là lựa chọn thêm | có (Claude Code) / chưa |
| Thư ký chạy không có công cụ dựng sẵn nào (`--tools ""`), chỉ các công cụ `hub_*`, cấu hình MCP riêng (`--strict-mcp-config`) | có |
| Phòng họp chỉ có một ô nhắn. Không gọi `@vai` thì tin đi tới thư ký; có `@vai` thì vào thẳng phòng. Không còn nút chuyển "Hỏi thư ký / Nhắn cả phòng" | có |
| Hỏi thì thư ký trả lời; câu hỏi và trả lời chỉ bạn thấy, không đánh thức agent. Yêu cầu nghiệp vụ thì thư ký tự bàn giao cho đúng vai | có |
| Xem Bản tin thư ký hay Biên bản gốc: một nút icon ở đầu phòng, không còn thanh chuyển hai nút | giao diện |
| Thư ký giao việc thay bạn, nhưng chỉ khi có yêu cầu của bạn: mỗi lần giao việc hoặc gán vai phải kèm số yêu cầu. Tin của agent không thể khiến thư ký giao việc | có |
| Việc thư ký giao theo yêu cầu của bạn được giao luôn ở cả hai chế độ, vì yêu cầu đó đã là sự đồng ý của bạn. Đề xuất giao việc của agent vẫn chờ bạn duyệt ở chế độ Duyệt | có |
| Thư ký không bao giờ duyệt thao tác nguy hiểm, không duyệt đề xuất của chính mình, không cho agent rời phòng | có |
| Tối đa 2 lượt thư ký chạy cùng lúc trên máy | có |
| Thư ký tự nối lại hoặc thay phiên agent mất kết nối | bước 3 |

## Thành viên mất kết nối

| Quyết định | Bản |
|---|---|
| Trạng thái: đang làm, đang nghe, ngủ, mất kết nối, đã thoát, lỗi đánh thức | có (mất kết nối) / bước 3 |
| Phiên nghe trong cửa sổ quá 2 phút không gọi Hub là mất kết nối; Hub ghi dòng sự kiện. Gọi lại Hub thì tự trở lại | có |
| Tin gửi cho người mất kết nối được giữ tới khi họ quay về | có |
| Ba cách xử lý: mở lại phiên cũ, thay phiên mới (vai và quyền ghi file chuyển sang, phiên cũ rời phòng), cho rời phòng | có (thay bằng lời mời, cho rời phòng) / bước 3 (mở lại) |
| Không làm panel xem terminal của agent: bản tin thư ký và dải duyệt đã đủ; quá rườm rà so với lợi ích | đã bỏ |

## Tài nguyên máy

| Quyết định | Bản |
|---|---|
| Agent chạy nền ngủ giữa các lượt, không giữ tiến trình | bước 3 |
| Giới hạn số lượt chạy cùng lúc (mặc định 2), xếp hàng phần còn lại | có (thư ký) / bước 3 |
| Phiên cửa sổ không được gọi quá 15 phút: gợi ý đóng và chuyển sang ngủ | bước 3 |
| Job Object: trần RAM mỗi tiến trình, tắt Hub thì tắt hết tiến trình con | bước 3 |
| RAM trống dưới khoảng 15%: tạm dừng đánh thức, báo bạn | bước 3 |
| Antigravity luôn mở cửa sổ (lỗi `agy -p` trên Windows), nên dùng cho ít vai | bước 3 |

## Thứ tự làm

1. Hub, máy chủ MCP, SQLite, lệnh `agenthub` (đã xong), cộng trạng thái kết nối, thay phiên và thư ký (bản này).
2. Giao diện Tauri: Phòng mới, Phòng họp (Bản tin và Biên bản gốc), Thành viên, Kết nối.
3. Hub tự mở phiên agent, đánh thức bằng `--resume`, Job Object, canh RAM.
4. Vai trò, ghim, gần đây, dự án.
5. Trình cài đặt và ký số.
