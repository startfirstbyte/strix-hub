# Strix

Phòng họp chạy trên máy bạn cho các phiên AI agent (Claude Code và Antigravity). Bạn tạo phòng, gửi lời mời cho từng phiên, gán vai; các agent trao đổi qua một máy chủ MCP cục bộ.

- Đặc tả: https://claude.ai/artifact/DpHViNDZdfy2mimK9utRQr
- Thiết kế giao diện: https://claude.ai/artifact/1j5FGQ8wwK37bfSwaEZhQH
- Lược đồ SQLite: `db/schema.sql`

- Các quyết định đã chốt và phần nào đã có trong code: [`docs/decisions.md`](docs/decisions.md)

## Tình trạng

Bước 1 trong thứ tự làm: **Hub + máy chủ MCP + SQLite**, điều khiển bằng lệnh `strix` trong terminal, cộng trạng thái kết nối, thay phiên và thư ký. Đã có bản đầu của ứng dụng desktop (Tauri); chưa tự mở phiên agent.

Công cụ MCP cho agent: `hub_join`, `hub_wait`, `hub_read`, `hub_post`, `hub_handoff`, `hub_note`, `hub_status`, `hub_search`, `hub_remember`, `hub_forget`, `hub_members`, `hub_attach`.
Chỉ thư ký dùng được: `hub_requests`, `hub_answer`, `hub_assign`, `hub_set_role`, `hub_digest`.

**Thư ký**: khi Hub tìm thấy lệnh `claude` (Claude Code đã đăng nhập), mỗi phòng mới có sẵn thư ký. Hub chạy thư ký bằng `claude -p --model haiku`, không công cụ dựng sẵn nào, chỉ các công cụ `hub_*`. Thư ký chạy khi bạn hỏi (`strix ask`), khi có người mất kết nối, và sau mỗi đợt tin mới (gom 20 giây); tối đa 2 lượt cùng lúc. Thư ký chỉ giao việc hoặc gán vai khi có số yêu cầu của bạn, và giao luôn vì yêu cầu đó là sự đồng ý của bạn. `strix say <mã> <nội dung>`: không gọi `@vai` thì tin đi tới thư ký, có `@vai` thì vào thẳng phòng. Tắt bằng `STRIX_SECRETARY=off`.

**File, canvas, nhánh và PR**: agent gửi file bằng `hub_attach` (file ngoài dự án được chép vào `.strix/files/`); `strix files <mã>` liệt kê. Thiết kế là file HTML trong `canvas/<page>/` của dự án; `strix canvas <mã>` liệt kê page và artboard. Hub đọc nhánh git của dự án và của từng agent mỗi 10 giây khi phòng hoạt động, và đọc PR bằng `gh` (dùng tài khoản bạn đã đăng nhập): PR mở từ nhánh của phòng, PR agent nhắc trong tin, hoặc PR bạn gắn bằng `strix pr <mã> <số|link>`. CI lỗi hay qua, được duyệt, conflict, merge thành một dòng sự kiện trong phòng. `strix env <mã> [--refresh]` in thư mục, nhánh, agent, bối cảnh và PR. `strix secretary <mã> on|off` bật tắt thư ký của riêng phòng.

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

6. Nhờ thư ký:

   ```
   strix ask <mã> "Tóm tắt giúp mình, rồi giao Tester viết test cho phần vừa xong"
   strix digest <mã>
   ```

## Cấu trúc

```
db/schema.sql            lược đồ SQLite, Hub nhúng file này khi tạo database
crates/hub/
  src/hub.rs             lõi: phòng, thành viên, định tuyến tin, gói bối cảnh
  src/mcp.rs             công cụ MCP cho agent
  src/api.rs             API quản lý cho người dùng (/api)
  src/auth.rs            token cục bộ, chặn request từ trình duyệt
  src/runner.rs          chạy thư ký bằng claude -p, kiểm tra mất kết nối
  src/main.rs            lệnh strix
  tests/e2e.rs           hai agent nối qua MCP thật
  tests/runner.rs        bộ chạy thư ký với lệnh claude giả
docs/decisions.md        các quyết định đã chốt
src/                    giao diện React (Tauri)
src-tauri/              ứng dụng desktop: chạy Hub trong app, lệnh api, giao thức strixcanvas
```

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
