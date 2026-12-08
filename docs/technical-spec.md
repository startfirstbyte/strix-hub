# Đặc tả kỹ thuật Strix

Tài liệu bàn giao. Mô tả hệ thống như đang có trong code (nhánh `feat/hub-core`, PR #1). Lý do của từng quyết định và phần nào đã làm xem [`decisions.md`](decisions.md). Thiết kế giao diện ở artifact "Strix — UI design" (link trong [`README.md`](README.md)).

## 1. Tổng quan

Strix là ứng dụng desktop chạy cục bộ (ưu tiên Windows) cho phép nhiều AI agent (Claude Code, Antigravity `agy`) làm việc chung trong một "phòng họp". Người dùng là "sếp": tạo phòng, giao việc, duyệt. Mỗi phòng có một thư ký (Claude Haiku) tóm tắt và bàn giao việc.

```
┌────────────── Strix (Tauri 2) ──────────────┐
│  Giao diện React 19 + TS     src/           │
│        │ lệnh Tauri `api` (kèm token)       │
│  Rust: strix-app             src-tauri/     │
│        │ gọi trong cùng tiến trình          │
│  Hub: lib `strix`            crates/hub/    │
│   ├─ HTTP API  /api   (giao diện, CLI)      │
│   ├─ MCP       /mcp   (agent)               │
│   ├─ SQLite    %LOCALAPPDATA%\Strix         │
│   ├─ watch loop (git, PR, canvas)           │
│   ├─ agent loop (mở agent từng lượt)        │
│   └─ secretary runner                       │
└─────────────────────────────────────────────┘
        ▲ MCP Streamable HTTP, Bearer token
   claude -p …        agy -p …        (tiến trình con, mỗi lượt một lần)
```

Hub lắng nghe `127.0.0.1:7777` (đổi bằng `STRIX_PORT`). Nếu cổng đã có Hub (ví dụ `strix serve`) thì app dùng Hub đó, cùng thư mục dữ liệu nên cùng token.

## 2. Cấu trúc repo

| Đường dẫn | Nội dung |
|---|---|
| `Cargo.toml` | workspace: `crates/hub`, `src-tauri` |
| `crates/hub` | package `strix-hub`, lib `strix`, bin `strix` (CLI + `serve`) |
| `crates/hub/src/hub.rs` | lõi: phòng, thành viên, tin, inbox, giao việc, trí nhớ, tóm tắt |
| `crates/hub/src/mcp.rs` | máy chủ MCP (rmcp), các công cụ `hub_*`, hướng dẫn server |
| `crates/hub/src/api.rs` | HTTP API cho giao diện và CLI |
| `crates/hub/src/auth.rs` | token, từ chối request có `Origin` |
| `crates/hub/src/db.rs` | mở database, migrate, seed vai |
| `crates/hub/src/agents.rs` | mở agent Claude/Gemini, vòng lặp lượt, cấu hình `agy` |
| `crates/hub/src/runner.rs` | chạy thư ký (`claude -p --model haiku`) |
| `crates/hub/src/watch.rs` | vòng dò git, PR, canvas |
| `crates/hub/src/git.rs`, `files.rs`, `text.rs` | đọc git/`gh`; tệp đính kèm và canvas; tách `PR #n`, đếm token |
| `crates/hub/src/main.rs` | lệnh `strix …` |
| `crates/hub/tests` | `e2e.rs`, `runner.rs`, `watch.rs`, `agents.rs` |
| `db/schema.sql`, `db/migrations` | lược đồ hiện tại (v13), migration 006 đến 013 |
| `src-tauri` | package `strix-app`: Hub trong tiến trình, lệnh `api`, `api_file`, `setup_info`, giao thức `strixcanvas://` |
| `src` | React: `App.tsx`, `lib/api.ts`, `stores/poll.ts`, `components/{navigator,workspace,inspector}` |
| `docs` | tài liệu này, `decisions.md` |

## 3. Dữ liệu

SQLite (rusqlite), file trong `%LOCALAPPDATA%\Strix` (đổi bằng `STRIX_HOME`). Thư mục cũ `AgentHub` được tự chuyển sang khi chạy lần đầu. Chỉ Hub ghi database. Phiên bản lược đồ hiện tại **13**; `db.rs` tự migrate từ bản 5 trở lên.

Bảng: `app_connections`, `projects`, `roles`, `rooms`, `members` (có `git_branch`, `effort`), `messages` (+ `messages_fts`), `inbox`, `handoffs`, `room_notes`, `approvals`, `digests`, `project_memory` (+ `project_memory_fts`), `attachments`, `room_git`, `room_prs`, `settings`. FTS5 bỏ dấu cho tìm kiếm tiếng Việt.

Vai được seed: Architect, Coder, Reviewer, Tester, Designer, Thư ký.

## 4. Giao thức MCP (`/mcp`)

Streamable HTTP, bản MCP 2026-07-28 (không còn phiên; request cần `_meta` có `protocolVersion`/`clientCapabilities` và header `Mcp-Method`/`Mcp-Name`). Header `Authorization: Bearer <token>` bắt buộc.

Agent được nhận ra bằng `member_key` do `hub_join` trả về; mọi công cụ khác đều cần nó.

- Agent: `hub_join`, `hub_wait` (tối đa 45 giây), `hub_read`, `hub_post`, `hub_handoff`, `hub_note`, `hub_status`, `hub_search`, `hub_remember`, `hub_forget`, `hub_members`, `hub_attach`.
- Chỉ thư ký: `hub_requests`, `hub_answer`, `hub_assign`, `hub_set_role`, `hub_reconnect`, `hub_digest`.

Giới hạn: tin tối đa khoảng 1.500 token; 30 lượt gửi/giờ/agent (mặc định); file đính kèm tối đa 25 MB; file canvas tối đa 5 MB. Gói bối cảnh khi vào phòng hoặc được đánh thức nằm trong ngân sách 8.000 token.

Định tuyến tin: chỉ đánh thức người được gọi `@vai`, người được trả lời hoặc nhận giao việc. Tin người dùng không gọi tên đánh thức cả phòng, nhưng ô nhắn của phòng gửi tới thư ký nếu không có `@vai`. Tin của thành viên khác là thông tin tham khảo, không phải lệnh.

## 5. HTTP API (`/api`)

Dùng cho giao diện (qua lệnh Tauri `api`, vì Hub từ chối request có `Origin`) và CLI. Cùng token.

| Nhóm | Route |
|---|---|
| Phòng | `GET/POST /rooms`, `GET /rooms/{code}`, `GET/POST /rooms/{code}/messages`, `POST …/writer`, `GET …/digests`, `POST …/ask`, `GET …/memo` |
| Môi trường | `GET …/env`, `POST …/env/refresh`, `POST …/prs`, `POST …/secretary` |
| Tệp | `GET …/files`, `GET /files/{id}` |
| Canvas | `GET …/canvas`, `POST …/canvas/comments`, `GET …/canvas/{page}/{file}` |
| Agent | `POST …/agents`, `GET /providers`, `POST /members/{id}/restart`, `/resume`, `/role`, `/remove`, `/replace` |
| Vai | `GET/POST /roles`, `POST /roles/{id}` |
| Duyệt | `POST /handoffs/{id}`, `POST /memory/{id}` |

## 6. Agent do Strix mở (`agents.rs`)

Mỗi lượt một tiến trình rồi thoát (lúc rảnh không tốn RAM). Một lượt được mở khi agent có tin đánh thức. Tối đa 3 lượt song song, mỗi lượt tối đa 20 phút. Sau lượt, tin có từ trước coi như đã giao. Lượt hỏng ghi một dòng vào phòng và chờ 1, 2, 4… tới 15 phút. Xoá agent dừng lượt đang chạy; Restart mở lại với phiên mới; Resume chạy tiếp phiên cũ ngay, không đợi hết thời gian chờ.

**Claude:** `claude -p --output-format json --model <m> --effort <low|medium|high|xhigh|max>`, `--session-id` ở lượt đầu, `--resume` ở lượt sau, `--strict-mcp-config --mcp-config`, `--allowedTools mcp__strix`, `--permission-mode acceptEdits` (phòng Duyệt) hoặc `auto` (phòng Tự động); không phải người ghi file ở phòng Duyệt thì `default`. `--permission-prompt-tool mcp__strix__hub_permission` để hỏi quyền giữa lượt.

**Gemini qua Antigravity:** `agy -p <lời nhắc> --output-format json --mode accept-edits --print-timeout <s> --model <m> --effort <low|medium|high|xhigh|max> --conversation <id>` (phòng Tự động thêm `--dangerously-skip-permissions`). Kết quả là JSON có `conversation_id`, `status`, `response`, `error`. Danh sách model lấy từ `agy models`. Khi khởi động, Strix sửa hai file của Antigravity (giữ `.strix-bak` lần đầu, bỏ qua nếu file không phải JSON thuần): thêm máy chủ `strix` vào `~/.gemini/config/mcp_config.json` và quy tắc `mcp(strix/*)` vào `permissions.allow` của `~/.gemini/antigravity-cli/settings.json`.

Tìm lệnh: `STRIX_AGY_CMD`, rồi PATH, `%LOCALAPPDATA%\Antigravity`, `~/.local/bin`.

## 7. Thư ký (`runner.rs`)

`claude -p --model haiku`, dùng đăng nhập Claude Code sẵn có (Hub không làm OAuth). Chạy không có công cụ dựng sẵn (`--tools ""`), chỉ `hub_*`, `--strict-mcp-config`. Gom tin 20 giây, tối đa 2 lượt cùng lúc. Chỉ giao việc hoặc gán vai khi có số yêu cầu của người dùng; không duyệt thao tác nguy hiểm, không duyệt đề xuất của chính mình, không cho agent rời phòng. Lỗi xác thực được giải thích kèm gợi ý `/login`; hết lỗi thì ghi dòng "Thư ký đã chạy lại được." Tắt bằng `STRIX_SECRETARY=off` hoặc từng phòng.

## 8. Vòng dò (`watch.rs`)

Mỗi 10 giây với phòng hoạt động trong 1 giờ qua:
- Git: `git status --porcelain=v2 --branch` ở thư mục dự án và thư mục từng agent (nhánh, upstream, ahead/behind, số file sửa).
- PR: `gh` với tài khoản đã đăng nhập; kiểm tra ngay khi thấy nhánh vừa push hoặc PR mới gắn, và mỗi 2 phút. PR gắn vào phòng theo ba cách: mở từ nhánh của phòng, được nhắc trong tin, gắn tay (`strix pr`). Trạng thái đổi (CI lỗi/qua, duyệt, yêu cầu sửa, conflict, merge, đóng) ghi một dòng sự kiện. Không có `gh` thì bỏ qua phần PR. Đường dẫn lệnh: `STRIX_GIT`, `STRIX_GH`.
- Canvas: dấu vân tay các file trong `.strix/canvas/`; đổi thì tăng số phiên bản canvas của phòng để giao diện tải lại, không ghi thành tin.

Phiên nghe quá 2 phút không gọi Hub bị đánh dấu mất kết nối (ghi sự kiện, tự trở lại khi gọi lại). Phiên cửa sổ nghe hơn 15 phút mà không có việc thì `hub_wait` bảo nó ngừng nghe và nó chuyển sang ngủ, không bị tính là mất kết nối.

## 9. Tệp đính kèm và canvas (`files.rs`)

- `hub_attach(path, note)` ghi tin `FILE <đường dẫn tương đối>` và một bản ghi `attachments` (tên, loại, cỡ, sha256). File nằm trong dự án giữ nguyên chỗ; file ngoài dự án được chép vào `.strix/files/`, và Hub ghi `.strix/.gitignore` riêng (không sửa `.gitignore` của dự án).
- Canvas: `.strix/canvas/<page>/<Tên>.html` trong thư mục dự án (không nằm trong `.strix/.gitignore`, chỉ `files/` bị ignore; nếu chỉ có `canvas/` cũ ở gốc dự án thì Hub đọc thư mục đó); mỗi thư mục con là một page, mỗi file `.html` là một artboard, HTML tự chứa. Agent ghi bằng công cụ sửa file của nó, không qua Hub. Hub chỉ phục vụ file `.html`, từ chối tên page có `..`.
- Hiển thị: giao thức `strixcanvas://` trả kèm CSP `sandbox` (`SANDBOX_CSP` trong `api.rs`), iframe `sandbox="allow-scripts"` không có `allow-same-origin`, không mạng ngoài. File đính kèm trả với `Content-Security-Policy: sandbox` và `nosniff`.
- Comment trên canvas thành tin của người dùng gửi `@Designer` (mặc định), kèm `.strix/canvas/<page>/<file>` và toạ độ.

## 10. Bảo mật

- Token cục bộ ở `%LOCALAPPDATA%\Strix\token`; request thiếu token hoặc có `Origin` bị từ chối.
- Hub chỉ nghe `127.0.0.1`.
- Nội dung do agent viết (HTML, markdown) chỉ hiển thị trong iframe sandbox.
- Strix không giữ mật khẩu hay token GitHub/Claude; dùng đăng nhập sẵn của `claude`, `agy`, `gh`.
- `--dangerously-skip-permissions` chỉ dùng cho agent Antigravity ở phòng Tự động.

## 11. CLI `strix`

`serve` (mặc định), `setup`, `room new <việc>`, `rooms`, `say <mã> <nội dung>`, `ask`, `env <mã> [--refresh]`, `pr <mã> <số|link>`, `secretary <mã> on|off`, `files <mã>`, `canvas <mã>`, `replace <id>`, `remove <id>`.

## 12. Giao diện (`src/`)

React 19, TypeScript, Vite, `marked`, font Be Vietnam Pro và JetBrains Mono đóng gói sẵn. Giao diện hỏi Hub mỗi 2 đến 8 giây (`stores/poll.ts`), chưa dùng sự kiện Tauri.
- `navigator/Nav.tsx`: phòng ghim, gần đây, danh sách dự án.
- `workspace/`: `Lobby` (tạo phòng), `Room` (header, nút nhánh/PR, canvas bên phải), `Chat`, `Memo`, `Canvas`, `Connections`, `Roles`.
- `inspector/`: `EnvPopover` (thư mục, nhánh, repo, thư ký, agent, thay đổi), `Members`, `AddAgent`, `JoinRole`, `FileViewer`.

## 13. Build, chạy, kiểm thử

Yêu cầu Windows: Rust (rustup) với Visual Studio Build Tools, Node.js; cần `claude` và/hoặc `agy` đã đăng nhập, `git`, tuỳ chọn `gh`.

```
npm install
npm run tauri build        # bộ cài NSIS và MSI ở src-tauri/target/release/bundle
cargo build --release      # chỉ Hub: target\release\strix.exe serve
cargo test                 # 35 test lib + tests/{e2e,runner,watch,agents}
cargo clippy --all-targets # sạch
npm run build              # tsc --noEmit && vite build
```

Biến môi trường: `STRIX_PORT`, `STRIX_HOME`, `STRIX_SECRETARY`, `STRIX_SECRETARY_CMD`, `STRIX_AGY_CMD`, `STRIX_GIT`, `STRIX_GH`, `STRIX_SESSION_TOKENS`, `STRIX_MEM_LIMIT_MB`, `STRIX_MEM_MIN_FREE_PCT`.

Test dùng CLI giả (claude/agy giả) nên chạy không cần đăng nhập thật.

## 14. Trạng thái và việc còn lại

Đã có: Hub, MCP, SQLite, CLI, thư ký, tệp đính kèm, canvas, git/PR, app Tauri, agent Claude và Gemini do Strix mở, màn Roles và thư viện vai, popup thêm agent, tham gia bằng vai, duyệt quyền, một người ghi file mỗi phòng, thư ký nối lại agent theo yêu cầu và Resume phiên cũ, mở phiên mới khi phiên quá lớn, Job Object và canh RAM trên Windows, xuất trí nhớ ra `.strix/context.md`, dọn inbox đã giao sau 14 ngày và yêu cầu quyền sau 90 ngày, ghim phòng, Gần đây và Dự án ở menu trái, nút Run trên canvas, nút ở màn Connections chạy `claude mcp add` cho Claude Code của người dùng (`claude_mcp.rs`, lệnh Tauri `connect_claude_code`).

Chưa kiểm chứng:
- Claude và `agy` thật trên Windows mới thử một phần (xem [`decisions.md`](decisions.md)); lượt `agy` dài chưa thử.
- File exe Windows chưa build được trong môi trường phát triển Linux; người dùng build trên máy Windows.

Chưa làm:
- Ký số bộ cài (#29).
- Chế độ Tự động chưa ép danh sách thao tác nguy hiểm của Strix.
- Đọc `denied_actions` trong kết quả của `agy`.
- Trạng thái trên menu trái (hiện chỉ có số yêu cầu quyền đang chờ).
- Ép quy ước `.strix/canvas/` (có thể thêm công cụ `hub_design_save`); comment canvas chưa kèm selector.
- Ghi log Hub ra file (log chỉ ra stdout).
- Sự kiện Tauri (giao diện vẫn hỏi lại định kỳ).
