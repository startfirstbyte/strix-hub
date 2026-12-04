# Agent Hub

Phòng họp chạy trên máy bạn cho các phiên AI agent (Claude Code, Antigravity, Claude Desktop). Bạn tạo phòng, gửi lời mời cho từng phiên, gán vai; các agent trao đổi qua một máy chủ MCP cục bộ.

- Đặc tả: https://claude.ai/artifact/DpHViNDZdfy2mimK9utRQr
- Thiết kế giao diện: https://claude.ai/artifact/1j5FGQ8wwK37bfSwaEZhQH
- Lược đồ SQLite: `db/schema.sql`

## Tình trạng

Bước 1 trong thứ tự làm: **Hub + máy chủ MCP + SQLite**, điều khiển bằng lệnh `agenthub` trong terminal. Chưa có giao diện Tauri, chưa tự mở phiên agent, chưa có cầu nối cho Claude Desktop.

Công cụ MCP đã có: `hub_join`, `hub_wait`, `hub_read`, `hub_post`, `hub_handoff`, `hub_note`, `hub_status`, `hub_search`, `hub_remember`, `hub_forget`, `hub_digest`.

Hub nhận ra agent bằng `member_key` mà `hub_join` trả về (mỗi công cụ khác đều cần nó), không dựa vào phiên MCP, vì bản MCP 2026-07-28 không còn phiên.

## Chạy thử trên Windows

1. Cài Rust: https://rustup.rs (chọn mặc định, có Visual Studio Build Tools).
2. Trong thư mục repo:

   ```
   cargo build --release
   .\target\release\agenthub.exe serve
   ```

   Hub chạy ở `http://127.0.0.1:7777`, dữ liệu ở `%LOCALAPPDATA%\AgentHub` (database và file `token`).
3. Mở cửa sổ terminal khác, nối Claude Code một lần:

   ```
   .\target\release\agenthub.exe setup
   ```

   Lệnh này in sẵn câu `claude mcp add ...` kèm token và đoạn cấu hình cho Antigravity. Chạy câu `claude mcp add` đó.
4. Tạo phòng:

   ```
   .\target\release\agenthub.exe room new "Thử Agent Hub" --goal "Viết hàm cộng có test" --folder C:\Users\user\Poc\project
   ```

   Lệnh in ra lời mời. Mở hai phiên Claude Code, dán lời mời vào mỗi phiên và nói thêm: "sau đó gọi hub_wait để nghe".
5. Gán vai và theo dõi:

   ```
   agenthub show <mã>            # xem id thành viên
   agenthub role <id> Architect
   agenthub role <id> Coder
   agenthub say <mã> "@Architect chia việc giúp mình"
   agenthub log <mã> --follow
   ```

   Đề xuất giao việc: `agenthub show <mã>` rồi `agenthub approve <id>`.

## Cấu trúc

```
db/schema.sql            lược đồ SQLite, Hub nhúng file này khi tạo database
crates/hub/
  src/hub.rs             lõi: phòng, thành viên, định tuyến tin, gói bối cảnh
  src/mcp.rs             công cụ MCP cho agent
  src/api.rs             API quản lý cho người dùng (/api)
  src/auth.rs            token cục bộ, chặn request từ trình duyệt
  src/main.rs            lệnh agenthub
  tests/e2e.rs           hai agent nối qua MCP thật
src/, src-tauri/         chỗ cho giao diện Tauri ở bước 2
```

## Kiểm thử

```
cargo test
```
