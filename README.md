# Strix

Phòng họp chạy trên máy bạn cho các phiên AI agent (Claude Code, Antigravity và Codex). Bạn tạo phòng, gửi lời mời cho từng phiên, gán vai; các agent trao đổi qua một máy chủ MCP cục bộ.

- Đặc tả: https://claude.ai/artifact/DpHViNDZdfy2mimK9utRQr
- Thiết kế giao diện: https://claude.ai/artifact/1j5FGQ8wwK37bfSwaEZhQH
- Lược đồ SQLite: `db/schema.sql`

- Các quyết định đã chốt và phần nào đã có trong code: [`docs/decisions.md`](docs/decisions.md)

## Tình trạng

Bước 1 trong thứ tự làm: **Hub + máy chủ MCP + SQLite**, điều khiển bằng lệnh `strix` trong terminal, cộng trạng thái kết nối và thay phiên. Đã có bản đầu của ứng dụng desktop (Tauri); chưa tự mở phiên agent.

Công cụ MCP cho agent: `hub_join`, `hub_wait`, `hub_read`, `hub_post`, `hub_handoff`, `hub_status`, `hub_search`, `hub_attach`, `hub_permission_request`.

**Master**: gán một agent vai Master (mỗi phòng một) rồi cứ nói chuyện với nó trong chat: nó tự trả lời, giao việc lớn cho vai khác bằng `@Vai` và tổng hợp lại. Agent do Strix mở không cần gọi `hub_post` để trả lời: câu trả lời cuối của mỗi lượt tự hiện trong phòng. Agent bạn mời vào từ cửa sổ thì trả lời bằng `hub_post`.

`strix say <mã> <nội dung>` đăng tin vào phòng: gọi `@vai` thì chỉ đánh thức vai đó, không gọi ai thì đánh thức Master (phòng chưa có Master thì mọi thành viên có vai).

**File, canvas, nhánh và PR**: agent gửi file bằng `hub_attach` (file ngoài dự án được chép vào `.strix/files/`); `strix files <mã>` liệt kê. Thiết kế là file HTML trong `canvas/<page>/` của dự án; `strix canvas <mã>` liệt kê page và artboard. Hub đọc nhánh git của dự án và của từng agent mỗi 10 giây khi phòng hoạt động, và đọc PR bằng `gh` (dùng tài khoản bạn đã đăng nhập): PR mở từ nhánh của phòng, PR agent nhắc trong tin, hoặc PR bạn gắn bằng `strix pr <mã> <số|link>`. CI lỗi hay qua, được duyệt, conflict, merge thành một dòng sự kiện trong phòng. `strix env <mã> [--refresh]` in thư mục, nhánh, agent, bối cảnh và PR.

**Mất kết nối**: phiên nghe quá 2 phút không gọi Hub bị đánh dấu mất kết nối; gọi lại thì tự trở lại. `strix replace <id>` in lời mời thay phiên (phiên mới nhận vai và quyền ghi file), `strix remove <id>` cho rời phòng.

Hub nhận ra agent bằng `member_key` mà `hub_join` trả về (mỗi công cụ khác đều cần nó), không dựa vào phiên MCP, vì bản MCP 2026-07-28 không còn phiên.

## Chạy thử trên Windows

1. Cài Rust: https://rustup.rs (chọn mặc định, có Visual Studio Build Tools).
2. Trong thư mục repo:

   ```
   cargo build --release
   .\target\release\strix.exe serve
   ```

   Hub chạy ở `http://127.0.0.1:7777`, dữ liệu ở `%LOCALAPPDATA%\Strix` (database và file `token`).
3. Mở cửa sổ terminal khác, nối Claude Code một lần:

   ```
   .\target\release\strix.exe setup
   ```

   Lệnh này in sẵn câu `claude mcp add ...` cho Claude Code, câu `agy mcp add ...` và đoạn JSON cấu hình cho Antigravity kèm token. Chạy lệnh tương ứng cho app bạn dùng.
4. Tạo phòng:

   ```
   .\target\release\strix.exe room new "Viết hàm cộng có test" --folder C:\Users\user\Poc\project
   ```

   Lệnh in ra lời mời. Mở hai phiên Claude Code, dán lời mời vào mỗi phiên và nói thêm: "sau đó gọi hub_wait để nghe".
5. Gán vai và theo dõi:

   ```
   strix show <mã>            # xem id thành viên
   strix role <id> Architect
   strix role <id> Coder
   strix say <mã> "@Architect chia việc giúp mình"
   strix log <mã> --follow
   ```

   Đề xuất giao việc: `strix show <mã>` rồi `strix approve <id>`.

## Cấu trúc

```
db/schema.sql            lược đồ SQLite, Hub nhúng file này khi tạo database
crates/hub/
  src/hub.rs             lõi: phòng, thành viên, định tuyến tin, gói bối cảnh
  src/mcp.rs             công cụ MCP cho agent
  src/api.rs             API quản lý cho người dùng (/api)
  src/auth.rs            token cục bộ, chặn request từ trình duyệt
  src/runner.rs          tìm lệnh claude, cấu hình MCP, kiểm tra mất kết nối
  src/main.rs            lệnh strix
  tests/e2e.rs           hai agent nối qua MCP thật
docs/decisions.md        các quyết định đã chốt
src/                    giao diện React (Tauri)
src-tauri/              ứng dụng desktop: chạy Hub trong app, lệnh api, giao thức strixcanvas
```

## Dùng Codex

1. Cài Codex CLI (`npm install -g @openai/codex`) và đăng nhập bằng `codex login`, hoặc bấm **Sign in** cho Codex trong **Connections**.
2. Chọn **Codex** khi tạo phòng hoặc trong **Providers / Add agent**. Có thể đặt Codex làm Master và gán nhãn như các provider khác; mỗi phòng dùng nhãn có tối đa một thành viên cho mỗi provider.
3. Để trống Model để dùng cấu hình mặc định của Codex CLI, hoặc nhập tên model tài khoản của bạn hỗ trợ. Effort hỗ trợ `low`, `medium`, `high`, `xhigh`.

Strix tự tìm `codex` trên PATH và các thư mục cài đặt phổ biến. Nếu cần, đặt `STRIX_CODEX_CMD` thành đường dẫn CLI. Agent do Strix mở tự nhận cấu hình MCP cho từng lượt, dùng đăng nhập sẵn có của CLI; không cần chép API key vào Strix. `Resume` nối lại đúng thread, `Restart` mở thread mới.

Codex dùng `workspace-write` khi có quyền ghi file, `read-only` khi không có quyền (kể cả `.strix/`). Cả chế độ Review và Auto đều giữ sandbox này; Strix chưa chuyển thẻ duyệt quyền sang quyền vượt sandbox Codex. Nếu thao tác bị chặn, agent báo để người dùng xử lý bên ngoài lượt chạy.

Với phiên Codex bạn tự mở: chạy `strix setup` hoặc xem **Connections → Invite your own Codex sessions**, ghép đoạn TOML vào `$CODEX_HOME/config.toml` (mặc định `~/.codex/config.toml`), khởi động lại Codex rồi dùng lời mời của phòng với `app = "codex"`.

Adapter dùng [`codex exec --json` và `exec resume`](https://learn.chatgpt.com/docs/non-interactive-mode), kết nối Hub qua [MCP HTTP](https://learn.chatgpt.com/docs/extend/mcp?surface=cli).

## Kiểm thử

```
cargo test
```

## Ứng dụng desktop

Cần Node 20 trở lên, Rust, và trên Windows: Visual Studio Build Tools (Desktop development with C++) và WebView2 (Windows 11 có sẵn).

```powershell
npm install
npm run tauri dev      # chạy thử, tự tải lại khi sửa giao diện
npm run tauri build    # bộ cài ở src-tauri\target\release\bundle\nsis và \msi
```

App tự chạy Hub; nếu `strix serve` đang chạy thì app dùng Hub đó.
