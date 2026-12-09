# Các quyết định đã chốt

Bản tóm các quyết định trong [đặc tả](https://claude.ai/artifact/DpHViNDZdfy2mimK9utRQr) và [thiết kế giao diện](https://claude.ai/artifact/1j5FGQ8wwK37bfSwaEZhQH), cộng các quyết định chốt sau khi đặc tả được viết. Khi hai nơi khác nhau, file này mới hơn.

Cột "Bản" cho biết phần đó đã có trong code chưa: **có** là đã có trong code (`crates/hub`, `src`, `src-tauri`), **một phần** là còn thiếu ý ghi kèm, **đã bỏ** là quyết định cũ không làm nữa.

## Sản phẩm

| Quyết định | Bản |
|---|---|
| Ứng dụng chạy cục bộ, ưu tiên Windows; macOS để sau | |
| Tên sản phẩm **Strix** (chi cú mèo; một đàn cú là "parliament", hợp với phòng họp agent). Trước đây tên Agent Hub. Lệnh `strix`, máy chủ MCP tên `strix`, dữ liệu ở `%LOCALAPPDATA%\Strix`, thư mục `.strix/` trong dự án. Thư mục dữ liệu cũ `AgentHub` được tự chuyển sang khi chạy lần đầu | có |
| Người dùng là "sếp": tạo phòng, giao việc, duyệt. Agent (Claude Code và Antigravity) là thành viên phòng. Không hỗ trợ Claude Desktop | có |
| Không giới hạn số thành viên trong phòng | có |
| Phong cách tối giản, bảng màu Sương sớm (sáng) và Sương đêm (tối), chữ Be Vietnam Pro, mono JetBrains Mono chỉ cho code | có |
| Giao diện ứng dụng bằng tiếng Anh. Thông báo của Hub cho agent vẫn tiếng Việt cho tới khi có quyết định khác | có |
| Chức năng trên giao diện ưu tiên nút icon; số thành viên chỉ là chữ nhỏ cạnh tên phòng ("4 agents") | có |

## Ứng dụng desktop

| Quyết định | Bản |
|---|---|
| Tauri 2, giao diện React 19 + TypeScript + Vite ở `src/`, phần Rust ở `src-tauri/` (crate `strix-app`). Font Be Vietnam Pro và JetBrains Mono đóng gói sẵn, không tải từ mạng | có |
| App chạy Hub trong cùng tiến trình. Nếu cổng đã có Hub (ví dụ `strix serve` đang chạy) thì dùng luôn Hub đó, cùng thư mục dữ liệu nên cùng token | có |
| Giao diện không gọi HTTP thẳng (Hub từ chối request có `Origin`): lệnh Tauri `api` gọi thay, kèm token. Chưa cần sự kiện Tauri: giao diện hỏi lại Hub mỗi 2 đến 8 giây | có |
| Artboard canvas nạp qua giao thức riêng `strixcanvas://`, trả kèm header CSP `sandbox` của Hub, trong iframe `sandbox="allow-scripts"`; markdown xem trong iframe `sandbox` không script | có |
| Comment trên canvas: bấm vào vị trí trên artboard, gửi kèm toạ độ (iframe khác origin nên chưa lấy được selector) | có |
| Agent do Strix mở chạy nền, mỗi lượt một tiến trình rồi thoát, nên lúc rảnh không tốn RAM. Lượt được mở khi agent có tin đánh thức; tối đa 3 lượt cùng lúc, mỗi lượt tối đa 20 phút | có |
| Claude: `claude -p --model --effort --session-id` ở lượt đầu, `--resume` ở lượt sau, `--strict-mcp-config` chỉ nối Strix, `--permission-mode acceptEdits` ở chế độ Duyệt và `auto` ở chế độ Tự động | có |
| Antigravity chạy qua Antigravity CLI `agy`: `agy -p --output-format stream-json --mode accept-edits --print-timeout --model --effort` (thêm `--dangerously-skip-permissions` ở chế độ Tự động), nối phiên bằng `--conversation <conversation_id>`. Agent Gemini CLI cũ (`gemini_cli`) được chuyển sang `antigravity` ở lượt chạy tới, bỏ id phiên và model cũ. Model lấy từ `agy models`, nút làm mới đọc lại. Effort của Antigravity: Low, Med, High, XHigh, Max | có |
| Strix tự thêm máy chủ `strix` (kèm `"disabled": false`) vào `~/.gemini/config/mcp_config.json` và quy tắc `mcp(strix/*)` vào `permissions.allow` của `~/.gemini/antigravity-cli/settings.json`, giữ bản `.strix-bak` lần đầu; file có chú thích (không phải JSON thuần) thì không sửa, chỉ báo | có |
| Đã bỏ Gemini CLI cũ (`gemini`): nhà cung cấp thứ hai là Antigravity (`agy`), vẫn giữ tương thích ngược cho bí danh `"gemini"` / `"gemini_cli"` và các hàng `gemini_cli` có sẵn trong `strix.db` | đã bỏ |
| Sau mỗi lượt, tin có từ trước lượt coi như đã giao, kể cả khi agent không đọc, để không chạy lại một lượt vô ích. Lượt hỏng ghi một dòng vào phòng và chờ 1, 2, 4… tới 15 phút mới thử lại | có |
| Xoá agent dừng ngay lượt đang chạy. Nút Restart mở lại agent với phiên mới; ở phòng `labels` các thao tác phiên nằm trong `ProvidersDialog` (Resume, Restart, Replace, Remove, Invite) | có |
| Agent vào phòng `roles` bằng lời mời mà chưa có vai: popup nhỏ ở góc để chọn vai (`JoinRole`). Phòng `labels` quản lý thành viên theo provider qua `ProvidersDialog` | có |
| Màn Roles: xem, sửa hướng dẫn của vai, thêm vai mới cho phòng `roles`. Agent nhận bản mới ở lượt sau | có |
| Bộ cài Windows: NSIS và MSI, build trên Windows bằng `npm run tauri build` | có (cấu hình) |

## Kết nối

| Quyết định | Bản |
|---|---|
| Hub là máy chủ MCP Streamable HTTP ở `127.0.0.1:7777/mcp`, viết bằng Rust (rmcp) | có |
| Không cần WebSocket. Agent gọi Hub qua MCP; giao diện và Hub nói chuyện qua lệnh và sự kiện Tauri | có (lệnh Tauri `api`); sự kiện Tauri chưa, giao diện hỏi lại định kỳ |
| Mỗi app bật kết nối một lần; Hub ghi cấu hình MCP của app (Claude Code, Antigravity) kèm token | có (#27): Hub tự ghi cấu hình Antigravity. Claude Code: người dùng bấm nút ở màn Connections thì app chạy `claude mcp add --scope user` (đã có mục `strix` thì `mcp remove` rồi thêm lại); không tự chạy lúc khởi động, không sửa thẳng `~/.claude.json`, không có route `/api`. `strix setup` và màn Connections vẫn in lệnh để copy |
| Đăng nhập CLI từ app (#68): nút **Sign in** / **Reconnect** / **Cancel** ở màn Connections chạy CLI trong pseudo-terminal (`portable-pty`, ConPTY trên Windows) ngay trong app qua các lệnh Tauri `start_login` / `send_login_input` / `cancel_login` (không có route `/api`), và phát sự kiện Tauri `login-event` (mỗi sự kiện mang `session` do UI sinh; UI bỏ qua sự kiện của phiên cũ). URL OAuth lấy từ hyperlink OSC 8 hoặc URL đã kết thúc trong output, app tự mở bằng opener. Với Claude, app chỉ tự gõ `/login` khi thấy prompt `? for shortcuts`; gặp prompt khác (trust, theme, menu) thì mở mini-terminal để người dùng tự trả lời. Với Claude, phiên đăng nhập còn hỏi `claude auth status --json` mỗi 3 giây, không phụ thuộc chữ CLI in ra: mốc lấy trước khi khởi chạy CLI (lệnh Tauri `start_login` chạy trên luồng blocking; bấm Cancel lúc đang khởi động thì phiên vừa tạo bị huỷ ngay); coi là xong khi `loggedIn` chuyển sang true, hoặc với Reconnect khi `loginExpiresAt` đổi so với lần đọc đầu tiên sau khi luồng đăng nhập bắt đầu (CLI vừa khởi động có thể tự làm mới token); không đọc được mốc thì chỉ dựa vào output như cũ. `GET /providers` trả thêm `logged_in` và `login_expires_at` (agy chưa có lệnh xem trạng thái nên là `null`); hai trường này luôn đọc lại kể cả khi trả kết quả cache. Màn Connections hiện Signed in / Session expired / Not signed in và đổi nút thành Reconnect khi đã có phiên. Một luồng chờ tiến trình con đóng master PTY khi CLI thoát để ConPTY trả EOF; hết 10 phút thì huỷ phiên. Hạn chế: phiên đăng nhập không chạy trong Job Object của `proctree`. Khi chạy ngầm trên Windows, `cli_shim::resolve()` bỏ qua shim `.cmd`/`.bat` của npm/pnpm để gọi thẳng `node.exe <entry.js>`, hoặc thẳng file `.exe` nếu gói npm phát hành binary native (lỗi hay shim lạ thì giữ nguyên lệnh gốc). Khi bật `RUST_LOG=strix=debug`, `proctree` có một luồng đọc cổng của Job Object: ghi log từng tiến trình ngay khi sinh ra (`JOB_OBJECT_MSG_NEW_PROCESS`) và đánh dấu tiến trình có cửa sổ `ConsoleWindowClass` đang hiện, vì cửa sổ nháy chỉ tồn tại vài chục ms nên không quét được lúc kết thúc lượt. Đo trên Windows: lúc mở app, `agy` tự mở tiến trình cập nhật nền (log "Spawned background update process") và nó tạo cửa sổ `PseudoConsoleWindow` nháy; vì vậy `GET /providers` (chạy `claude --version`, `agy --version`, `agy models`) được giữ cache 10 phút theo từng CLI (khóa theo đường dẫn), `?refresh=1` (nút làm mới model ở Add agent, nút Check again ở Connections) mới chạy lại; CLI chưa cài hoặc đọc phiên bản hỏng thì không cache | có (#68, #69; trạng thái qua `claude auth status`) |
| Bỏ Claude Desktop: chỉ Claude Code và Antigravity, nên không cần cầu nối stdio `strix-mcp.exe` | có |
| Token cục bộ ở `%LOCALAPPDATA%\Strix\token`; request không có token bị từ chối; request có header `Origin` (từ trình duyệt) bị từ chối | có |
| Agent được nhận ra bằng `member_key` mà `hub_join` trả về, không dựa vào phiên MCP (bản MCP 2026-07-28 bỏ phiên). Mọi công cụ khác đều cần `member_key` | có |
| Vào lại phòng: gọi `hub_join` với `member_key` cũ, giữ vai và tin chưa đọc | có |

## Phòng, vai, quyền

| Quyết định | Bản |
|---|---|
| Tạo phòng (#63, #26): màn `New room` chọn thư mục (tìm, gần đây, mở thư mục; Enter chọn kết quả đầu, Esc đóng) và cấu hình provider/Master/nhãn (bật `Claude` / `Antigravity`, chọn 1 Master và nhãn cho từng provider; chọn sẵn từ phòng `labels` gần nhất qua `GET /room-defaults`), không có ô nhập mục tiêu, mặc định chế độ `review`. Phòng mới mang tên tạm `"New room"` và tự đặt lại theo tin đầu của người dùng. Phòng luồng cũ `roles` vẫn tương thích qua payload cũ | có (#63, #26) |
| Thêm agent / Quản lý phiên: trong phòng `labels`, mỗi provider (`Claude`, `Antigravity`) chỉ có tối đa một thành viên hoạt động (`status != 'removed'`), quản lý qua `ProvidersDialog` (chọn nhãn, model/effort, đặt Master, `Resume`, `Restart`, `Replace`, `Remove`, `Invite`). Phòng `roles` giữ popup `AddAgent` (chọn nhà cung cấp, vai, model, effort High/Med/Low/XHigh/Max, và "Invite a session instead") | có (#63) |
| Danh sách model: Claude dùng bí danh luôn trỏ bản mới nhất (sonnet, opus, haiku, fable); Antigravity đọc từ `agy models` (mặc định `default`). Nút làm mới đọc lại CLI và phiên bản của nó; danh sách lưu trong máy | có |
| Dự án là một thư mục; dự án được tạo khi chọn thư mục lúc tạo phòng. Bỏ mục "Thêm dự án từ thư mục" ở menu trái | có |
| Menu trái (#28): Pinned (phòng đã ghim, chỉ hiện khi có), Recent (các phòng còn lại, hoạt động mới nhất trước: tin cuối trong phòng hoặc lần người dùng tạo/nhắn), Projects (dự án của các phòng đang mở, xếp theo tên; mở ra thấy các phòng, gồm cả phòng đã ghim). Ghim bằng nút ghim cạnh tên phòng; chỉ người dùng ghim (`POST /api/rooms/{code}/pin`), không có công cụ MCP. Dùng cột `rooms.pinned` có sẵn, không đổi lược đồ. Phòng đã đóng không hiện và không ghim được. Trạng thái mở/đóng dự án chỉ giữ trong phiên app | có (#28) |
| Vai → Nhãn (#63): luồng mới dùng nhãn thay vai — 6 nhãn có sẵn (`Planning`, `Code`, `Design`, `Design review`, `Code review`, `Testing`) và nhãn tự tạo (`GET`/`POST /labels`, `POST /members/{id}/labels`), lưu DB (`labels`, `member_labels`); một thành viên có thể giữ nhiều nhãn. Cột `rooms.flow` phân biệt `roles` và `labels` (phòng cũ giữ `roles`, không chuyển đổi). Phòng `roles` vẫn giữ 6 vai mẫu (Architect, Coder, Reviewer, Tester, Designer, Master) và thư viện vai (#25: Debugger, Security, DevOps, Writer, Researcher qua `GET`/`POST /roles/library`, trùng tên hiện đã thêm) | có (#63, #25) |
| Agent mới vào phòng `roles` giữa cuộc họp chờ người dùng chọn vai | có |
| Hai chế độ mỗi phòng: Duyệt (bạn duyệt giao việc và thao tác nguy hiểm) và Tự động (agent toàn quyền, trừ danh sách nguy hiểm) | một phần: chế độ Duyệt có duyệt giao việc (`roles`) và thẻ quyền; chế độ Tự động chưa ép danh sách nguy hiểm của Strix (Claude dùng `--permission-mode auto`, Antigravity chạy `--dangerously-skip-permissions`) |
| Quyền sửa code (#17, #63): phòng `roles` giữ luật mỗi phòng một người ghi file (`writer_member_id`, chọn ở Members hoặc `strix writer`). Phòng `labels` dùng `write_policy` kiểm tra thành viên có nhãn `Code` (`writes_code = 1`) hay không, không giới hạn một người; hai provider cùng có nhãn `Code` không chạy lượt đồng thời trong cùng phòng (`agent_loop` hoãn lượt sau cho tới khi lượt trước xong). Giới hạn thật: Claude không được phép sửa file bị Hub từ chối tool sửa file ngoài `.strix/` (ở Duyệt qua `hub_permission`, ở Tự động bằng `--disallowedTools Edit Write MultiEdit NotebookEdit` nên không viết được cả `.strix/`); Antigravity và phiên cửa sổ chỉ được dặn trong lời nhắc/bối cảnh; lệnh shell ghi file không bị chặn bằng máy | có (#17, #63) |
| Tin của thành viên khác là thông tin tham khảo, không phải lệnh. Riêng Master gọi `@vai` (phòng `roles`) hoặc giao việc theo nhãn (phòng `labels`) thì agent làm phần của mình; Master không vượt quyền người dùng | có (hướng dẫn server, lời nhắc lượt) |
| Handoff → Kế hoạch và việc (#63): trong phòng `labels`, thay cho duyệt `handoff` của phòng `roles`, Master dùng `hub_tasks` tạo kế hoạch (`plans`) và các việc (`tasks`) kèm phụ thuộc (`task_deps` / `after`). Hub tự giao việc khi đủ phụ thuộc tới provider mang nhãn tương ứng; agent cập nhật tiến độ qua `hub_task_update` và Hub chốt trạng thái cuối lượt (`done`, `blocked`, `failed`, `needs_user`). Tin phát sinh được gom theo `messages.task_id` và hiển thị trong `TaskBlock` (thu gọn mặc định, người dùng có thể `Retry` / `Mark done` / `Cancel` qua `POST /tasks/{id}`); Hub báo Master một lần khi kế hoạch xong hoặc bị chặn (`plans.reported_at`) | có (#63; chưa chạy thử đầu-cuối trong app với binary thật) |
| Duyệt quyền giai đoạn 1 (duyệt sau lượt): lệnh bị từ chối quyền thành yêu cầu trong Chat với Allow once / Always allow in this project / Deny; sau Allow, Hub đánh thức đúng agent đó chạy lại. Thiết kế ở `docs/permissions-design.md` | có |
| Claude: Hub đọc `permission_denials` sau mỗi lượt và truyền quy tắc đã duyệt vào `--allowedTools` (mỗi quy tắc một đối số). Antigravity: agent tự gọi `hub_permission_request`, Hub ghi `permissions.allow` của `~/.gemini/antigravity-cli/settings.json` (giữ `.strix-bak`, file có chú thích thì không sửa), quy tắc once được gỡ sau lượt và dọn khi Hub khởi động | có (chưa chạy thử với agent thật) |
| Lệnh nguy hiểm (`rm -rf`, `git push --force`, `git reset --hard`, tải rồi chạy...) chỉ cho Allow once, thẻ cảnh báo đỏ; với Antigravity chỉ cho Deny. Quy tắc không được rộng hơn lệnh gốc. Yêu cầu hết hạn sau 24 giờ | có |
| `PowerShell` được xử lý như `Bash`: quy tắc đề xuất `PowerShell(<hai từ đầu>:*)`, qua cùng kiểm tra nguy hiểm. Tên công cụ ghi trần chỉ cho công cụ chỉ đọc (`WebFetch`, `WebSearch`, `Read`, `Glob`, `Grep`...) và công cụ MCP cụ thể; `PowerShell`, `Bash`, `Edit`... trần là quá rộng. Migration v9 thu hồi quy tắc trần có sẵn và báo vào phòng | có |
| Tiền tố có biến thể nguy hiểm (`git push/reset/clean/checkout/branch/rebase`, `rm`, `rmdir`, `rd`, `del`, `erase`, `Remove-Item`, `ri`, `npm publish`, `cargo publish`): quy tắc đề xuất khớp đúng nguyên lệnh, không có `:*`. Người dùng tự sửa thành quy tắc có wildcard phủ các tiền tố này (`git push:*`, `git:*`...) thì chỉ cho Allow once (kể cả lệnh có `*` thật như `rm *.log`). Migration v10 thu hồi quy tắc Always kiểu này đã lưu và báo vào phòng. Antigravity chỉ nhận tên lệnh (`command(git)`) nên quy tắc Bash đã chuyển vẫn rộng hơn lệnh gốc | có (Claude); Antigravity chưa |
| Nhận diện lệnh ghép bỏ qua ký tự trong nháy: `git commit -m "<message>"` đề xuất `Bash(git commit:*)`. Trong nháy kép `$(...)` và backtick vẫn tính là ghép; nháy không đóng cũng là ghép. Quy tắc khớp nguyên lệnh giữ đúng khoảng trắng | có |
| Lệnh ghép (`|`, `;`, `&&`, `||`, `&`, xuống dòng) được tách thành từng đoạn, mỗi đoạn một quy tắc; thẻ có ô chọn và ô sửa cho từng quy tắc. Chuyển hướng (`2>&1`, `> file`, `< in`) không thành quy tắc riêng. Đoạn đã có quy tắc Always của dự án bao phủ thì không đề xuất lại. Không tách an toàn được (vòng lặp, điều kiện, `$(...)`, backtick, heredoc, nhóm `{}`/`()`) thì giữ khớp nguyên văn và chỉ cho Allow once. Nhiều quy tắc lưu trong cột `rule` có sẵn, mỗi dòng một cái, không đổi lược đồ | có (chưa chạy thử với agent thật) |
| Quyền chỉ có hiệu lực ở lượt bắt đầu sau lúc duyệt (P5). Quy tắc của lượt được đọc lại ngay trước khi mở tiến trình (sau khi chờ chỗ chạy). Duyệt một thẻ mà agent còn thẻ khác đang chờ thì lượt kế lùi 5 giây (`members.wake_after`) để gom các lần duyệt; thẻ cuối thì chạy ngay. Yêu cầu đang chờ gộp theo (agent, công cụ, quy tắc). Quy tắc once bị tiêu ở lượt đầu tiên mang nó (Hub không biết lượt có chạy lệnh đó không). Tin cấp quyền dặn agent đang giữa lượt đừng thử lại mà dừng lượt; sau lượt, quy tắc cấp cho agent mà lượt không mang theo thì Hub gửi tin mới gọi lượt sau (nếu agent đã đọc tin cấp quyền giữa lượt). Lệnh nguy hiểm gộp vào thẻ thường thì thẻ chuyển đỏ. Thẻ chờ quá 24 giờ chưa quét không gộp yêu cầu mới và không làm lùi lượt. Log Hub ghi các quy tắc của mỗi lượt | có |
| Tin quyền vào phòng (cấp, từ chối, gọi lại sau lượt) cắt mỗi quy tắc còn 60 ký tự như dòng "xin quyền" (P6). Thẻ đang chờ báo đỏ khi quy tắc đề xuất đã được quy tắc Always của dự án bao phủ: lệnh vẫn bị chặn tức là quy tắc đó không có hiệu lực. Tính lúc liệt kê thẻ (`already_allowed`), không đổi lược đồ | có |
| Lệnh không có quy tắc khớp được (nhiều dòng, dấu phẩy, quy tắc sai dạng): khi Claude đang chờ ngay trong lượt (`in_turn`), thẻ có Allow once, Hub trả "cho phép" cho đúng lần chạy đó và không lưu quy tắc; lệnh nguy hiểm và Antigravity vẫn chỉ Deny. Hết thời gian chờ mà chưa duyệt thì thẻ đóng (`expired`) và agent được báo đừng chạy lại. Quy tắc phải đúng một dạng `Tên`/`Tên(...)`, không dính quy tắc thứ hai (`A(x) / B(y)`; ngoặc trong nháy không tính); quy tắc cũ sai dạng bị bỏ khỏi `--allowedTools`. Khung chat ẩn dòng Hub "xin quyền / đã cấp quyền" khi thẻ tương ứng còn trong danh sách, dòng quyết định chỉ còn lệnh rút gọn | có (PR #79) |
| Duyệt quyền trong lượt (giai đoạn 2): agent Claude do Strix mở chạy với `--permission-prompt-tool mcp__strix__hub_permission`. Cần quyền thì Claude Code gọi Hub; quy tắc Always của dự án đã bao phủ (lệnh không nguy hiểm) thì cho luôn, không thì Hub ghi hoặc gom vào thẻ quyền và giữ lần gọi tới 5 phút. Người dùng bấm trong lúc đó thì lượt chạy tiếp ngay (quyền một lần dùng luôn, không gọi lượt mới); quá 5 phút thì trả từ chối kèm lời dặn dừng lượt, thẻ vẫn mở và duyệt sau thì đánh thức như giai đoạn 1. Agent được nhận ra qua header `x-strix-member` trong cấu hình MCP riêng mỗi agent (`agent-mcp-<id>.json`, chỉ có trong lúc lượt chạy). Lệnh người dùng đã quyết trong lượt không bị mở lại thẻ từ `permission_denials` sau lượt. Strix đặt `MCP_TOOL_TIMEOUT` và `CLAUDE_CODE_MCP_AUTO_BACKGROUND_MS` (6 phút) để Claude Code không bỏ lần chờ sau 2 phút. Lượt đang chờ vẫn chiếm một suất chạy và đồng hồ 20 phút. Antigravity vẫn theo giai đoạn 1 | có (đã chạy thử với Claude Code 2.1.337) |
| Phạm vi Always theo vai, thêm bên cạnh Always theo dự án (#12): thẻ quyền của agent Claude đã có vai có thêm nút "Always allow for <vai>" (API `decision: "always_role"`, CLI `strix allow <id> role`). Quy tắc lưu kèm `permission_rules.role_id` (NULL = cả dự án, như cũ) và chỉ áp cho agent đang giữ vai đó lúc nạp lượt, lúc hỏi quyền trong lượt và lúc xét thẻ đã được phép. Đổi vai thì lượt sau theo vai mới. Xoá vai thì quy tắc của vai bị xoá theo, không nới ra thành quy tắc cả dự án. Đã có quy tắc cả dự án thì cấp theo vai không thêm dòng. Antigravity không có (quy tắc ghi vào file dùng chung cả máy). Danh sách quy tắc ghi rõ vai. Migration v11 | có (Claude); Antigravity không áp dụng |

## Tin nhắn và tiết kiệm token

| Quyết định | Bản |
|---|---|
| Agent nói với nhau dạng gọn: PLAN, DONE, WIP, ASK, BLOCKED; nêu việc, file, `@vai`. Không dán code, ghi vào file và gửi đường dẫn | có (hướng dẫn server) |
| Chỉ đánh thức người được gọi `@vai` (phòng `roles`), người được trả lời, hoặc người nhận giao việc (`handoff` ở `roles`, điều phối `tasks` theo phụ thuộc ở `labels`). Tin người dùng không gọi tên chỉ đánh thức Master; phòng chưa có Master thì đánh thức cả phòng. Người khác đọc tin ở lượt sau | có |
| Tin tối đa khoảng 1.500 token; dài hơn bị trả lại. Riêng câu trả lời cuối Strix tự đăng được tới 6.000 token, dài hơn bị cắt | có |
| Giới hạn số lượt gửi tin mỗi giờ của mỗi agent (mặc định 30) | có |
| Gói bối cảnh khi vào phòng hoặc được đánh thức: thông tin phòng và hướng dẫn vai (chỉ khi vừa vào, vào lại, đổi vai, đổi người ghi hoặc mở phiên mới), tin mới trong ngân sách 8.000 token. Không còn trí nhớ dự án, tóm tắt, ghi chú (2026-12-08) | có |
| Gom tin 20 đến 30 giây rồi mới đánh thức một lần. Agent Strix mở (#16): tin của agent khác chỉ đánh thức sau 20 s (`AGENT_BATCH_SECS`), các tin tới trong lúc đó vào chung một lượt; tin của người dùng và của Hub (cấp quyền...) đánh thức ngay | có |
| Phiên quá lớn thì mở phiên mới với gói bối cảnh thay vì `--resume` (#15). Cỡ phiên lưu ở `members.session_tokens`: Claude lấy `usage` của lời gọi cuối trong transcript `~/.claude/projects/*/<phiên>.jsonl` (cỡ ngữ cảnh thật, tự nhỏ lại sau khi Claude Code thu gọn), không đọc được thì cộng phần mới của lượt theo `usage` trong kết quả JSON; Antigravity không báo nên mỗi lượt tính 10k. Từ 150k token (đổi bằng `STRIX_SESSION_TOKENS`) thì trước lượt kế Hub đặt phiên mới (Claude: id mới; Antigravity: bỏ `--conversation`), báo một dòng vào phòng, và `hub_read` trả đủ gói bối cảnh kèm các tin gần nhất trong ngân sách. Nút Restart dùng cùng đường này nên cũng trả đủ gói | có (Antigravity chỉ ước lượng theo số lượt) |

## Bối cảnh và lưu trữ

| Quyết định | Bản |
|---|---|
| Hub giữ sự thật; không dựa vào context riêng trong phiên của agent | có |
| Hai lớp: tin chưa đọc và lịch sử cũ (tìm bằng `hub_search`, FTS5 bỏ dấu). Trước đây năm lớp, bỏ tóm tắt phòng, ghi chú phòng và trí nhớ dự án (2026-12-08) | có |
| Trí nhớ dự án do agent đề xuất (`hub_remember`, `hub_forget`), người dùng duyệt. Bỏ cùng Memo (2026-12-08) | đã bỏ |
| Xuất trí nhớ dự án ra `.strix/context.md`. Bỏ cùng Memo (2026-12-08); file đã ghi trong dự án được giữ nguyên, Strix không cập nhật hay xoá | đã bỏ |
| Chỉ Hub ghi database. Không tự xoá nội dung trao đổi; chỉ dọn dòng inbox đã giao sau 14 ngày và yêu cầu quyền (mọi trạng thái) sau 90 ngày, lúc Hub khởi động rồi mỗi 6 giờ (`sweep_old_data`). Quy tắc tạo từ yêu cầu đã xoá vẫn giữ. Hub chưa lưu log ra file (log chỉ ra stdout), nên chưa có log để dọn | có |

## Thư ký và Memo

| Quyết định | Bản |
|---|---|
| Bỏ hẳn thư ký và Memo (2026-12-08, theo yêu cầu người dùng). Không còn vai và thành viên thư ký, vòng chạy `claude -p --model haiku`, bản tin, hỏi thư ký (`strix ask`), biến `STRIX_SECRETARY`; không còn tab Memo, ghi chú phòng, trí nhớ dự án, tóm tắt phòng, cùng các công cụ MCP và route đi theo. Ô nhắn chỉ đăng tin vào phòng (không `@` thì theo định tuyến ở mục Master). Phòng không còn tab, chỉ có Chat. Database giữ nguyên bảng `digests`, `room_notes`, `project_memory` để không mất dữ liệu; migration v14 đánh dấu thành viên thư ký là đã rời phòng và xoá vai thư ký (agent thật đang giữ vai này thành người chỉ quan sát, đề xuất giao việc gửi tới vai này bị xoá). Hướng dẫn vai Architect và Researcher mẫu chưa sửa tự bỏ phần nhắc `hub_note` | có |
| `STRIX_SECRETARY_CMD` đổi tên thành `STRIX_CLAUDE_CMD` (tên cũ vẫn nhận). Cấu hình MCP gốc của agent Claude là `claude-mcp.json` trong thư mục dữ liệu; lúc khởi động Hub xoá `agent-mcp.json` và `secretary-mcp.json` cũ vì có token | có |
| Thiết kế cũ: thư ký mỗi phòng viết bản tin, trả lời câu hỏi, giao việc và nối lại agent theo yêu cầu (#18); phòng có hai tab Chat và Memo | đã bỏ |

## Master và phản hồi trong chat

| Quyết định | Bản |
|---|---|
| Người dùng nói chuyện với một thành viên giữ Master như nói với Claude Code (2026-12-08). Phòng `roles` nhận diện vai mẫu "Master" bằng `roles.template_id = 'master'` (DB cũ được migration v15 thêm và nâng vai "Master" có sẵn); phòng `labels` nhận diện Master bằng `rooms.master_member_id` (đổi bằng `POST /rooms/{code}/master` hoặc `strix master`) | có (#63) |
| Mỗi phòng một Master: ở `roles`, gán vai hoặc mở agent Master thứ hai bị từ chối kèm tên người đang giữ (Replace chuyển vai vẫn được); ở `labels`, chuyển Master sang provider còn lại cập nhật `rooms.master_member_id` | có (#63) |
| Lượt thành công của agent do Strix mở: câu trả lời cuối (Claude: `result`; agy: `response`) được đăng thành tin của agent. Đánh thức người được `@` (không theo luật trả lời tin); người gửi không phải Master và lượt đó có tin đánh thức của agent hoặc giao việc thì đánh thức thêm Master. Master chỉ đánh thức người được `@`. Chạm giới hạn tin mỗi giờ thì vẫn đăng nhưng không đánh thức ai | có (chưa chạy thử với agent thật) |
| Không đăng khi: rỗng, trùng y nguyên một tin agent đã `hub_post` trong lượt, lượt bị dừng hoặc hỏng, agent đã rời phòng hay bị thay, chỉ quan sát hoặc chưa có vai. Agent mời vào từ cửa sổ vẫn trả lời bằng `hub_post` | có |
| Lượt chỉ được gọi bằng dòng của Hub (cấp quyền, Resume) không tính là agent gọi, nên câu trả lời của nó không tự đánh thức Master | có (giới hạn đã biết) |
| Chat hiện "<vai> is working…" cho agent đang chạy lượt (theo lượt còn chạy, kể cả khi agent tự `hub_status` done hay waiting giữa lượt); ô nhập nói rõ đang nhắn Master; Add agent chọn sẵn Master khi phòng chưa có và khoá lựa chọn đó khi đã có (cả popup chọn vai và màn Members). Lượt bị cắt ngang vì Hub tắt được đưa về chờ lúc khởi động | có |
| Trong lúc agent do Strix mở chạy lượt, người dùng xem được các bước kế hoạch, công cụ đang chạy và 20 công cụ vừa xong (`MemberView.activity` ở `/api`). Hub đọc stdout từng dòng (`claude -p --output-format stream-json --verbose`, `agy --output-format stream-json`); kế hoạch lấy từ công cụ `hub_plan` (Claude chạy ngầm không có công cụ todo) hoặc `update_steps` của agy. Activity trên bộ nhớ được xoá bởi `ActivityGuard` khi lượt kết thúc; riêng trong phòng `labels`, `SaveTaskActivityGuard` ở `run_spawned` lưu lại `run_seconds`, `tool_count`, `steps_json` và `tools_json` vào bảng `tasks` trước khi `ActivityGuard` xoá để `TaskBlock` hiển thị lại sau lượt. Stdout lưu để đọc kết quả sau lượt chỉ gồm sự kiện `init`/`result` và các dòng không phải sự kiện (khoảng 4 đến 8 MB), không giữ kết quả công cụ | có (#63; đã thử Hub với `claude` thật ở luồng cũ; chưa thử đầu-cuối trong app desktop với `claude` và `agy` thật) |
| Tin của agent trong Chat hiện dạng Markdown (#67): dựng từ token của `marked.lexer` thành phần tử React, không dùng `dangerouslySetInnerHTML`, HTML trong tin chỉ hiện thành chữ, không tải ảnh. Tiền tố `DONE`, `ASK`, `BLOCKED`, `PLAN`, `WIP` ở đầu tin thành badge, đoạn đầu làm câu dẫn. Link `file:///...#L12-L40` (và đường dẫn trần, hậu tố `:12`) thành chip `tên-file :12–40`, hover xem đường dẫn đầy đủ; bấm vào thì xem nội dung ngay trong app (FileViewer, như file đính kèm), không bao giờ mở bằng chương trình của hệ điều hành, nên file chạy được (sh, bat, exe, py...) chỉ hiện thành chữ chứ không chạy. Lệnh Tauri `read_local_file` chỉ đọc: đường dẫn tuyệt đối, file thật sau khi theo symlink; chữ đọc tối đa 2 MB (dài hơn thì báo chỉ hiện phần đầu), ảnh png/jpg/gif/webp/bmp/ico tối đa 10 MB thành `data:` URL (SVG hiện thành chữ), file có byte NUL ở 8 KB đầu thì báo không xem được. Chip có khoảng dòng thì khung xem đánh số dòng, tô sáng và cuộn tới khoảng đó; đường dẫn tương đối hiện chip không bấm được. Link web chỉ nhận `http`/`https`, mở bằng `openUrl` (capability `opener:allow-open-url` có scope `http://*`, `https://*`; trước đó không có scope nên mọi `openUrl` trong app đều bị từ chối); scheme khác thành chữ thường. Code block có nhãn ngôn ngữ và Copy; hàng meta có Copy cả tin và Raw / Formatted | có (chưa thử trong app) |

## Tệp đính kèm

| Quyết định | Bản |
|---|---|
| Người dùng đính kèm file ở ô chat (chọn file, kéo thả, dán ảnh), tối đa 25 MB mỗi file; file lưu trong `.strix/files/` của dự án, hiện ngay trên tin nhắn và agent nhận được đường dẫn. Bỏ chip trước khi gửi (kể cả lúc đang tải) hoặc rời phòng khi còn chip thì Hub xoá bản ghi (`DELETE /api/rooms/{code}/files/{id}`) và xoá file nếu nó còn đúng nội dung đã tải lên và không bản ghi nào khác trỏ tới. Mỗi lần tải lên tạo một file mới (không dùng lại file trùng tên và nội dung) nên không xoá nhầm file có từ trước. Đóng app khi còn chip chưa gửi thì file vẫn nằm lại. Dán từ Word/Excel (có chữ kèm ảnh vẽ lại) chỉ dán chữ | có (chưa thử trong app) |
| Agent gửi file bằng `hub_attach(path, note)`: Hub ghi một tin `FILE <đường dẫn>` kèm bản ghi trong bảng `attachments` (tên, loại, cỡ, sha256) | có |
| File trong thư mục dự án được giữ nguyên chỗ, chỉ lưu đường dẫn tương đối. File ngoài thư mục dự án (ví dụ ảnh Gemini sinh ra) được chép vào `.strix/files/` trong dự án | có |
| Hub ghi `.strix/.gitignore` để file chép vào không lọt vào git; không sửa `.gitignore` của dự án | có |
| Tối đa 25 MB một file. Agent khác đọc file thẳng từ ổ đĩa theo đường dẫn, nên không cần công cụ `hub_open` | có |
| Giao diện: thẻ file trong Chat, xem markdown (Preview / Source) và ảnh (lightbox, zoom). API trả nội dung file với `Content-Security-Policy: sandbox` và `nosniff` | có |

## Canvas thiết kế

| Quyết định | Bản |
|---|---|
| Thiết kế là file HTML tự chứa trong `.strix/canvas/<page>/<Tên>.html` của thư mục dự án (gom chung `.strix/`, tránh đụng thư mục `canvas/` của dự án; không bị ignore nên vẫn vào git). Dự án cũ chỉ có `canvas/` ở gốc thì Hub vẫn đọc thư mục đó, cho tới khi có `.strix/canvas/`; hướng dẫn vai Designer mẫu chưa sửa tự chuyển sang đường dẫn mới. Mỗi thư mục con là một page, mỗi file là một artboard. Agent viết bằng công cụ sửa file của nó, không qua Hub, nên không tốn token truyền nội dung | có (quy ước, hướng dẫn server) |
| Không dùng máy ảo hay container: giao diện hiển thị mỗi artboard trong iframe `sandbox` không có `allow-same-origin`, không cho mạng ngoài | có |
| Bật canvas bằng nút icon trên header phòng: canvas mở thành bảng bên phải, chat thu lại khoảng 420px bên trái để vừa xem vừa trao đổi. Kéo thanh dọc giữa hai khung để đổi độ rộng (chat tối thiểu 320px, canvas 360px), nhấp đúp về 420px, độ rộng được nhớ trên máy. Không làm tab Design riêng | có |
| Thanh trên canvas: chọn page, xem tất cả hoặc một artboard, chạy thử, mở thư mục, phóng to, đóng. Thanh công cụ dưới: Select, Pan, Comment, về artboard đầu tiên (Shift+1), Ask Designer. Zoom ở góc phải dưới. Chạy thử là nút Run/Stop (#26): mở artboard đang chọn (Select bấm vào artboard để chọn; mặc định cái đầu của page) toàn khung canvas để tương tác, cùng iframe `sandbox="allow-scripts"`; Stop hoặc Esc để thoát. Nút Play/phóng to trên từng artboard và bấm đúp vẫn là lối tắt | có (#26) |
| Thêm vai mẫu Designer: viết thiết kế vào `.strix/canvas/`, báo DONE kèm đường dẫn file | có |
| Comment trên canvas thành tin của bạn gửi `@vai` (mặc định Designer), kèm vị trí `.strix/canvas/<page>/<file>` và selector, nên đi qua định tuyến bình thường | một phần: gửi toạ độ, chưa kèm selector |
| Hub dò thay đổi file canvas mỗi 10 giây với phòng đang hoạt động và tăng số phiên bản canvas của phòng để giao diện tải lại. Thay đổi canvas không ghi thành tin, để agent không tốn token | có |

## Nhánh git và PR

| Quyết định | Bản |
|---|---|
| Hub tự đọc git trong thư mục dự án và thư mục của từng agent (worktree): nhánh, upstream, số commit đi trước và sau, số file đang sửa. Agent không phải báo | có |
| Đọc bằng một lệnh `git status --porcelain=v2 --branch` mỗi 10 giây cho phòng có hoạt động trong 1 giờ qua, thay cho theo dõi file `.git` (đơn giản hơn và đúng cả với worktree) | có |
| PR đọc bằng `gh` với tài khoản bạn đã đăng nhập; Hub không làm OAuth, không giữ token GitHub. Không có `gh` thì bỏ qua phần PR | có |
| PR gắn vào phòng theo ba cách: PR mở từ nhánh của phòng, agent nhắc tới link PR hoặc `PR #số` trong tin, bạn gắn bằng tay | có |
| Kiểm tra PR ngay khi thấy nhánh vừa push hoặc có PR mới được gắn, và mỗi 2 phút khi phòng đang hoạt động; có lệnh làm mới bằng tay. PR đã merge hoặc đóng không hỏi lại. Đọc PR lỗi (chưa đăng nhập `gh`, mất mạng) chỉ là cảnh báo, không chặn phần git. Chưa dùng ETag | có |
| Khi trạng thái PR đổi (CI lỗi hoặc qua, được duyệt, yêu cầu sửa, conflict, merge, đóng), Hub ghi một dòng sự kiện ngắn vào phòng. Agent đọc nó ở lượt sau | có |
| Giao diện: một nút icon nhánh trên header, có chấm màu theo trạng thái PR, mở popover Environment and changes (thư mục, nhánh, repo, Instructions, Context, Agents, Permissions, Changes). Không hiện dòng nhánh/PR trên header vì rối | có |

## Thành viên mất kết nối

| Quyết định | Bản |
|---|---|
| Trạng thái: đang làm, đang nghe, ngủ, mất kết nối, đã thoát, lỗi đánh thức. Agent Strix mở: giữa các lượt là ngủ (`waiting`, UI "Asleep"); lượt hỏng giữ trạng thái ngủ và ghi `members.wake_error` (UI "Wake failed", chấm đỏ), lượt chạy được hoặc Restart thì xoá. "Mất kết nối" (`offline`) chỉ còn cho phiên nghe quá 2 phút không gọi Hub. Migration v12 | có (#16) |
| Phiên nghe trong cửa sổ quá 2 phút không gọi Hub là mất kết nối; Hub ghi dòng sự kiện. Gọi lại Hub thì tự trở lại | có |
| Tin gửi cho người mất kết nối được giữ tới khi họ quay về | có |
| Ba cách xử lý: mở lại phiên cũ, thay phiên mới (vai và quyền ghi file chuyển sang, phiên cũ rời phòng), cho rời phòng | có (thay bằng lời mời, cho rời phòng, mở lại phiên cũ bằng Resume, mở phiên mới bằng Restart) |
| Mở lại phiên cũ (#19), nút Resume (`POST /members/{id}/resume`), hiện khi agent mất kết nối hoặc lượt hỏng. Agent Strix mở: dừng lượt đang chạy nếu có, xoá lỗi đánh thức và thời gian chờ thử lại, giữ id phiên nên lượt sau chạy `--resume`/`--conversation` và nhớ việc đang làm; dòng sự kiện "được mở lại" đánh thức agent nên nó chạy ngay, kể cả khi không còn tin chờ. Lượt bắt đầu trước lần mở lại mà hỏng thì không ghi lỗi, không lùi lượt sau. Chưa có phiên thì lượt sau mở phiên mới. Agent nối từ cửa sổ: Strix không mở được cửa sổ đó, nên đưa lời nhắn có `room_url` và `member_key` để dán vào cửa sổ cũ (hoặc mới); agent vào lại đúng thành viên cũ, giữ vai và tin đang giữ. Restart và Resume đều bỏ thời gian chờ thử lại trong vòng agent | có |
| Không làm panel xem terminal của agent: tin trong phòng và dải duyệt đã đủ; quá rườm rà so với lợi ích | đã bỏ |

## Tài nguyên máy

| Quyết định | Bản |
|---|---|
| Agent chạy nền ngủ giữa các lượt, không giữ tiến trình | có |
| Giới hạn số lượt chạy cùng lúc (agent 3), xếp hàng phần còn lại | có |
| Phiên cửa sổ không được gọi quá 15 phút: gợi ý đóng và chuyển sang ngủ. "Không được gọi" nghĩa là phiên cửa sổ cứ lặp `hub_wait` mà không có tin đánh thức và không dùng công cụ nào khác hơn 15 phút (vòng chờ đứt quá 2 phút thì tính lại). Khi đó `hub_wait` bảo agent ngừng nghe và báo người dùng có thể đóng cửa sổ, phòng có một dòng sự kiện, thành viên hiện ngủ (`waiting` kèm `members.slept_at`, UI "Asleep") thay vì mất kết nối; tin vẫn được giữ. Gọi lại Hub hoặc vào lại bằng Resume thì bình thường và đồng hồ tính lại; Resume, thay phiên và cho rời phòng vẫn dùng được. Không áp dụng cho agent Strix mở, người chỉ quan sát, agent chưa có vai, agent đang chờ duyệt quyền, hoặc có đề xuất giao việc chờ duyệt (do nó gửi hay gửi tới vai của nó). Agent vừa gửi tin gọi đồng đội, giao việc, ASK hoặc BLOCKED thì được chờ trả lời tới 1 giờ. Migration v13 | có (#20) |
| Job Object: trần RAM mỗi tiến trình, tắt Hub thì tắt hết tiến trình con. Chỉ Windows: mỗi lượt agent nằm trong một job riêng, tạo ở trạng thái treo rồi gán job mới cho chạy để không sót tiến trình con. Lượt kết thúc vì bất cứ lý do gì (xong, quá giờ, Restart, Resume, xoá khỏi phòng, Hub tắt hay chết) thì cả cây bị tắt, kể cả tiến trình agent để chạy nền. Lượt tính là xong khi tiến trình chính thoát, không đợi tiến trình cháu còn giữ stdout. Trần mặc định 8192 MB bộ nhớ cấp phát mỗi tiến trình, đổi bằng `STRIX_MEM_LIMIT_MB` (`off` hoặc `0` là bỏ trần, job vẫn giữ). Lượt hỏng mà có tiến trình chạm trần thì lỗi ghi rõ. Không tạo hay gán được job thì ghi log và vẫn chạy lượt | có (#21) |
| RAM trống dưới khoảng 15%: tạm dừng đánh thức, báo bạn. Chỉ Windows (`GlobalMemoryStatusEx`, RAM vật lý còn trống trên tổng). Dưới ngưỡng thì vòng agent không mở lượt mới, kể cả lượt đang xếp hàng chờ chỗ; lượt đang chạy vẫn tiếp tục; tin và yêu cầu được giữ, không tính lỗi, không lùi lượt. Trống từ ngưỡng cộng 5 điểm (mặc định 20%) thì tự chạy lại. Phòng có agent đang phải chờ nhận một dòng sự kiện mỗi đợt tạm dừng và một dòng khi chạy lại, không đánh thức ai; giao diện hiện dải cảnh báo trong phòng. Đổi ngưỡng bằng `STRIX_MEM_MIN_FREE_PCT` (`off` hoặc `0` là không canh) | có (#22) |
| `agy -p` có báo lỗi treo khi không có terminal (google-antigravity/antigravity-cli#318). Strix đặt `--print-timeout` bằng hạn của lượt để không treo mãi. Đã thử `agy` 1.5.25 trên Windows 11 đúng kiểu Strix gọi (không console, stdin null, output qua pipe, `--output-format json`): 3 lượt mới, 1 lượt `--conversation` và 1 lượt trong Job Object (`proctree::spawn`, thử cả `claude -p`) đều thoát, không treo, nên không dùng ConPTY; lượt dài chưa thử. Ở lượt không có `--dangerously-skip-permissions`, lệnh cần quyền bị agy tự từ chối: vẫn `SUCCESS`, `response` rỗng, kèm `denied_actions`; Strix chưa đọc phần này | đã kiểm tra (#23) |

## Thứ tự làm

1. Hub, máy chủ MCP, SQLite, lệnh `strix`, trạng thái kết nối, thay phiên, tệp đính kèm, canvas, nhánh git và PR (đã xong).
2. Giao diện Tauri: Phòng mới, Phòng họp (Chat, canvas bên cạnh), Thành viên, Vai, Kết nối (đã có).
3. Strix tự mở agent Claude và Antigravity, đánh thức bằng `--resume` / `--conversation` (đã xong). Job Object trên Windows (đã xong). Canh RAM trên Windows (đã xong).
4. Vai trò (đã có màn Roles), ghim, gần đây, dự án ở menu trái (đã xong, #28). Luồng phòng dùng nhãn, kế hoạch & việc, quản lý phiên theo provider (đã có code, #63; chờ chạy thử đầu-cuối trong app desktop với binary thật).
5. Trình cài đặt (đã cấu hình NSIS và MSI) và ký số (chưa, #29).
