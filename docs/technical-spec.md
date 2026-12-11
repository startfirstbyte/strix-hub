# Đặc tả kỹ thuật Strix

Tài liệu bàn giao. Mô tả hệ thống như đang có trong code (nhánh `feat/hub-core`, PR #1). Lý do của từng quyết định và phần nào đã làm xem [`decisions.md`](decisions.md). Thiết kế giao diện ở artifact "Strix — UI design" (link trong [`README.md`](README.md)).

## 1. Tổng quan

Strix là ứng dụng desktop chạy cục bộ (ưu tiên Windows) cho phép nhiều AI agent (Claude Code, Antigravity `agy`) làm việc chung trong một "phòng họp". Người dùng là "sếp": tạo phòng, giao việc, duyệt.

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
│   └─ agent loop (mở agent từng lượt)        │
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
| `crates/hub/src/hub.rs` | lõi: phòng, thành viên, tin, inbox, giao việc, gói bối cảnh |
| `crates/hub/src/transport/` | router, công cụ MCP `hub_*`, HTTP API, xác thực token và kiểm tra `Origin` |
| `crates/hub/src/storage/` | mở SQLite, migrate, seed vai và dọn dữ liệu cũ |
| `crates/hub/src/agents/` | vòng đời lượt chạy, đăng nhập CLI, cấu hình MCP và adapter của từng provider |
| `crates/hub/src/rooms/` | tệp đính kèm, canvas và thư viện vai |
| `crates/hub/src/tasks/` | kế hoạch, công việc và điều phối theo phụ thuộc |
| `crates/hub/src/permissions/` | yêu cầu duyệt, quy tắc cấp quyền và lượt đang chờ duyệt |
| `crates/hub/src/projects/` | đọc git/`gh` và theo dõi git, PR, canvas |
| `crates/hub/src/text.rs` | tách `PR #n`, đếm token và xử lý văn bản dùng chung |
| `crates/hub/src/main.rs` | lệnh `strix …` |
| `crates/hub/tests` | `e2e.rs`, `watch.rs`, `agents.rs`, `memguard.rs`, `proctree.rs`, `reply.rs` |
| `db/schema.sql`, `db/migrations` | lược đồ hiện tại (v17), migration 006 đến 017 |
| `src-tauri` | package `strix-app`: Hub trong tiến trình, lệnh `api`, `api_file`, giao thức `strixcanvas://` |
| `src` | React: `App.tsx`, `lib/api.ts`, `stores/poll.ts`, `components/{navigator,workspace,inspector}` |
| `docs` | tài liệu này, `decisions.md` |

## 3. Dữ liệu

SQLite (rusqlite), file trong `%LOCALAPPDATA%\Strix` (đổi bằng `STRIX_HOME`). Thư mục cũ `AgentHub` được tự chuyển sang khi chạy lần đầu. Chỉ Hub ghi database. `storage/db.rs` tự migrate từ bản 5 lên phiên bản hiện tại.

Bảng: `app_connections`, `projects`, `roles`, `rooms`, `members` (có `git_branch`, `effort`), `messages` (+ `messages_fts`), `inbox`, `handoffs`, `room_notes`, `approvals`, `digests`, `project_memory` (+ `project_memory_fts`), `attachments`, `room_git`, `room_prs`, `settings`. FTS5 bỏ dấu cho tìm kiếm tiếng Việt. `room_notes`, `digests`, `project_memory` (+ `project_memory_fts`) không còn dùng, giữ lại dữ liệu cũ.

Vai được seed: Architect, Coder, Reviewer, Tester, Designer, Master (nhận diện bằng `template_id = 'master'`, mỗi phòng một người).

## 4. Giao thức MCP (`/mcp`)

Streamable HTTP, bản MCP 2026-07-28 (không còn phiên; request cần `_meta` có `protocolVersion`/`clientCapabilities` và header `Mcp-Method`/`Mcp-Name`). Header `Authorization: Bearer <token>` bắt buộc.

Agent được nhận ra bằng `member_key` do Hub tạo khi mở agent và đưa vào lời nhắc của mỗi lượt (kèm cấu hình MCP riêng cho lượt); mọi công cụ đều cần nó, `member_key` lạ bị báo lỗi rõ. Đã bỏ `hub_join`, `hub_wait` và luồng phiên tự mở bằng link mời (#83).

- `hub_read`, `hub_post`, `hub_status`, `hub_plan`, `hub_search`, `hub_history`, `hub_attach`, `hub_tasks`, `hub_task_update`, `hub_permission_request`. Claude Code dùng `hub_permission` qua `--permission-prompt-tool`.

Giới hạn: tin tối đa khoảng 1.500 token; 30 lượt gửi/giờ/agent (mặc định); file đính kèm tối đa 25 MB; file canvas tối đa 5 MB. Ngân sách tin trong gói bối cảnh là 32.000 token khi mở phiên mới và 8.000 khi nối phiên.

Định tuyến tin: chỉ đánh thức người được gọi `@vai`, người được trả lời hoặc nhận giao việc. Tin người dùng không gọi tên chỉ đánh thức Master, phòng chưa có Master thì đánh thức cả phòng. Tin của thành viên khác là thông tin tham khảo, không phải lệnh; Master gọi `@vai` thì agent làm phần thuộc vai.

## 5. HTTP API (`/api`)

Dùng cho giao diện (qua lệnh Tauri `api`, vì Hub từ chối request có `Origin`) và CLI. Cùng token.

| Nhóm | Route |
|---|---|
| Phòng | `GET/POST /rooms`, `GET /rooms/{code}`, `GET/POST /rooms/{code}/messages`, `POST …/writer` |
| Môi trường | `GET …/env`, `POST …/env/refresh`, `POST …/prs` |
| Tệp | `GET …/files`, `GET /files/{id}` |
| Canvas | `GET …/canvas`, `POST …/canvas/comments`, `GET …/canvas/{page}/{file}` |
| Agent | `POST …/agents`, `GET /providers`, `POST /members/{id}/restart`, `/resume`, `/role`, `/remove` |
| Vai | `GET/POST /roles`, `POST /roles/{id}` |
| Duyệt đề xuất giao việc đã lưu | `POST /handoffs/{id}` |

## 6. Agent do Strix mở (`agents/`)

Mỗi lượt một tiến trình rồi thoát (lúc rảnh không tốn RAM). Một lượt được mở khi agent có tin đánh thức. Tối đa 3 lượt song song, mỗi lượt mặc định tối đa 60 phút hoạt động (đổi bằng `STRIX_TURN_TIMEOUT_MINS`). Đồng hồ tạm dừng khi chờ người dùng duyệt quyền trong lượt. Sau lượt, tin có từ trước coi như đã giao. Lượt hỏng ghi một dòng vào phòng và chờ 1, 2, 4… tới 15 phút. Xoá agent dừng lượt đang chạy; Restart mở lại với phiên mới; Resume chạy tiếp phiên cũ ngay, không đợi hết thời gian chờ. Lúc khởi động, agent còn ghi `working` (lượt bị cắt ngang) được đưa về chờ.

**Việc đánh `done` giữa lượt** (phòng `labels`): Hub ghi vào bảng tạm `pending_results`; việc phụ thuộc hiện ở trạng thái `waiting_dep`. Khi lượt kết thúc, `settle_task_turn` lưu ID câu trả lời cuối vào `tasks.result_msg_id` rồi giao việc phụ thuộc và báo cáo kế hoạch. Việc hoàn tất mà thiếu câu trả lời cuối chỉ chuyển ghi chú cho việc phụ thuộc. Khởi động lại thì `reset_interrupted_tasks` giao các việc đang bị giữ.

**Câu trả lời cuối:** lượt thành công thì `post_turn_reply` (`hub.rs`) đăng `result` (Claude) hoặc `response` (agy) thành tin chat của agent, tối đa 6.000 token. Đánh thức người được `@`; người gửi không phải Master mà lượt được agent hoặc giao việc gọi thì đánh thức thêm Master. Quá giới hạn tin mỗi giờ thì không đánh thức ai. Bỏ qua khi rỗng, trùng tin đã `hub_post` trong lượt, lượt bị dừng hoặc hỏng, agent đã rời phòng, chỉ quan sát hoặc chưa có vai.

**Claude:** `claude -p --output-format json --model <m> --effort <low|medium|high|xhigh|max>`, `--session-id` ở lượt đầu, `--resume` ở lượt sau, `--strict-mcp-config --mcp-config` (cấu hình riêng mỗi agent, dựng từ `claude-mcp.json`), `--allowedTools mcp__strix`, `--permission-mode acceptEdits` (phòng Duyệt) hoặc `auto` (phòng Tự động); không phải người ghi file ở phòng Duyệt thì `default`. `--permission-prompt-tool mcp__strix__hub_permission` để hỏi quyền giữa lượt.

**Gemini qua Antigravity:** `agy -p <lời nhắc> --output-format json --mode accept-edits --print-timeout <s> --model <m> --effort <low|medium|high|xhigh|max> --conversation <id>` (phòng Tự động thêm `--dangerously-skip-permissions`). Kết quả là JSON có `conversation_id`, `status`, `response`, `error`. Danh sách model lấy từ `agy models`. Khi khởi động, Strix sửa hai file của Antigravity (giữ `.strix-bak` lần đầu, bỏ qua nếu file không phải JSON thuần): thêm máy chủ `strix` vào `~/.gemini/config/mcp_config.json` và quy tắc `mcp(strix/*)` vào `permissions.allow` của `~/.gemini/antigravity-cli/settings.json`.

Tìm lệnh: `STRIX_CLAUDE_CMD` (tên cũ `STRIX_SECRETARY_CMD`), rồi PATH, `~/.local/bin` cho `claude`; `STRIX_AGY_CMD`, rồi PATH, `%LOCALAPPDATA%\Antigravity`, `~/.local/bin`.

## 7. Vòng dò (`projects/watch.rs`)

Mỗi 10 giây với phòng hoạt động trong 1 giờ qua:
- Git: `git status --porcelain=v2 --branch` ở thư mục dự án và thư mục từng agent (nhánh, upstream, ahead/behind, số file sửa).
- PR: `gh` với tài khoản đã đăng nhập; kiểm tra ngay khi thấy nhánh vừa push hoặc PR mới gắn, và mỗi 2 phút. PR gắn vào phòng theo ba cách: mở từ nhánh của phòng, được nhắc trong tin, gắn tay (`strix pr`). Trạng thái đổi (CI lỗi/qua, duyệt, yêu cầu sửa, conflict, merge, đóng) ghi một dòng sự kiện. Không có `gh` thì bỏ qua phần PR. Đường dẫn lệnh: `STRIX_GIT`, `STRIX_GH`.
- Canvas: dấu vân tay các file trong `.strix/canvas/`; đổi thì tăng số phiên bản canvas của phòng để giao diện tải lại, không ghi thành tin.

Vòng nền `cleanup_loop` trong `storage/maintenance.rs` dọn dữ liệu cũ sau khi tính năng phiên cửa sổ được gỡ (#83).

## 8. Tệp đính kèm và canvas (`rooms/files.rs`)

- `hub_attach(path, note)` ghi tin `FILE <đường dẫn tương đối>` và một bản ghi `attachments` (tên, loại, cỡ, sha256). File nằm trong dự án giữ nguyên chỗ; file ngoài dự án được chép vào `.strix/files/`, và Hub ghi `.strix/.gitignore` riêng (không sửa `.gitignore` của dự án).
- Canvas: `.strix/canvas/<page>/<Tên>.html` trong thư mục dự án (không nằm trong `.strix/.gitignore`, chỉ `files/` bị ignore; nếu chỉ có `canvas/` cũ ở gốc dự án thì Hub đọc thư mục đó); mỗi thư mục con là một page, mỗi file `.html` là một artboard, HTML tự chứa. Agent ghi bằng công cụ sửa file của nó, không qua Hub. Hub chỉ phục vụ file `.html`, từ chối tên page có `..`.
- Hiển thị: giao thức `strixcanvas://` trả kèm CSP `sandbox` (`SANDBOX_CSP` trong `transport/api.rs`), iframe `sandbox="allow-scripts"` không có `allow-same-origin`, không mạng ngoài. File đính kèm trả với `Content-Security-Policy: sandbox` và `nosniff`.
- Comment trên canvas thành tin của người dùng gửi `@Designer` (mặc định), kèm `.strix/canvas/<page>/<file>` và toạ độ.

## 9. Bảo mật

- Token cục bộ ở `%LOCALAPPDATA%\Strix\token`; request thiếu token hoặc có `Origin` bị từ chối.
- Hub chỉ nghe `127.0.0.1`.
- Nội dung do agent viết (HTML, markdown) chỉ hiển thị trong iframe sandbox.
- Strix không giữ mật khẩu hay token GitHub/Claude; dùng đăng nhập sẵn của `claude`, `agy`, `gh`.
- `--dangerously-skip-permissions` chỉ dùng cho agent Antigravity ở phòng Tự động.

## 10. CLI `strix`

`serve` (mặc định), `room new <việc>`, `rooms`, `say <mã> <nội dung>`, `env <mã> [--refresh]`, `pr <mã> <số|link>`, `files <mã>`, `canvas <mã>`, `remove <id>`.

## 11. Giao diện (`src/`)

React 19, TypeScript, Vite, `marked`, font Be Vietnam Pro và JetBrains Mono đóng gói sẵn. Giao diện hỏi Hub mỗi 2 đến 8 giây (`stores/poll.ts`), chưa dùng sự kiện Tauri.
- `navigator/Nav.tsx`: phòng ghim, gần đây, danh sách dự án.
- `workspace/`: `Lobby` (tạo phòng), `Room` (header, nút nhánh/PR, canvas bên phải), `Chat`, `Canvas`, `Connections`, `Roles`.
- `inspector/`: `EnvPopover` (thư mục, nhánh, repo, agent, quyền, thay đổi), `Members`, `AddAgent`, `FileViewer`.

## 12. Build, chạy, kiểm thử

Yêu cầu Windows: Rust (rustup) với Visual Studio Build Tools, Node.js; cần `claude` và/hoặc `agy` đã đăng nhập, `git`, tuỳ chọn `gh`.

```
npm install
npm run tauri build        # bộ cài NSIS và MSI ở src-tauri/target/release/bundle
cargo build --release      # chỉ Hub: target\release\strix.exe serve
cargo test                 # test lib + tests/{e2e,watch,agents,memguard,proctree,reply}
cargo clippy --all-targets # sạch
npm run build              # tsc --noEmit && vite build
```

Biến môi trường: `STRIX_PORT`, `STRIX_HOME`, `STRIX_CLAUDE_CMD`, `STRIX_AGY_CMD`, `STRIX_GIT`, `STRIX_GH`, `STRIX_SESSION_TOKENS`, `STRIX_MEM_LIMIT_MB`, `STRIX_MEM_MIN_FREE_PCT`.

Test dùng CLI giả (claude/agy giả) nên chạy không cần đăng nhập thật.

## 13. Trạng thái và việc còn lại

Đã có: Hub, MCP, SQLite, CLI, tệp đính kèm, canvas, git/PR, app Tauri, agent Claude và Gemini do Strix mở, màn Roles và thư viện vai, popup thêm agent (thêm agent bằng cách mở nó), duyệt quyền, một người ghi file mỗi phòng, Resume phiên cũ, mở phiên mới khi phiên quá lớn, Job Object và canh RAM trên Windows, dọn inbox đã giao sau 14 ngày và yêu cầu quyền sau 90 ngày, ghim phòng, Gần đây và Dự án ở menu trái, nút Run trên canvas.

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
