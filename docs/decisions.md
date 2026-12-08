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
| Giao diện ứng dụng bằng tiếng Anh. Thông báo của Hub cho agent và bản tin thư ký vẫn tiếng Việt cho tới khi có quyết định khác | có |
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
| Antigravity chạy qua Antigravity CLI `agy`: `agy -p --output-format json --mode accept-edits --print-timeout --model --effort` (thêm `--dangerously-skip-permissions` ở chế độ Tự động), nối phiên bằng `--conversation <conversation_id>`. Agent Gemini CLI cũ (`gemini_cli`) được chuyển sang `antigravity` ở lượt chạy tới, bỏ id phiên và model cũ. Model lấy từ `agy models`, nút làm mới đọc lại. Effort của Antigravity: Low, Med, High, XHigh, Max | có |
| Strix tự thêm máy chủ `strix` (kèm `"disabled": false`) vào `~/.gemini/config/mcp_config.json` và quy tắc `mcp(strix/*)` vào `permissions.allow` của `~/.gemini/antigravity-cli/settings.json`, giữ bản `.strix-bak` lần đầu; file có chú thích (không phải JSON thuần) thì không sửa, chỉ báo | có |
| Đã bỏ Gemini CLI cũ (`gemini`): nhà cung cấp thứ hai là Antigravity (`agy`), vẫn giữ tương thích ngược cho bí danh `"gemini"` / `"gemini_cli"` và các hàng `gemini_cli` có sẵn trong `strix.db` | đã bỏ |
| Sau mỗi lượt, tin có từ trước lượt coi như đã giao, kể cả khi agent không đọc, để không chạy lại một lượt vô ích. Lượt hỏng ghi một dòng vào phòng và chờ 1, 2, 4… tới 15 phút mới thử lại | có |
| Xoá agent dừng ngay lượt đang chạy. Nút Restart mở lại agent với phiên mới | có |
| Agent vào phòng bằng lời mời mà chưa có vai: popup nhỏ ở góc để chọn vai | có |
| Màn Roles: xem, sửa hướng dẫn của vai, thêm vai mới. Agent nhận bản mới ở lượt sau | có |
| Bộ cài Windows: NSIS và MSI, build trên Windows bằng `npm run tauri build` | có (cấu hình) |

## Kết nối

| Quyết định | Bản |
|---|---|
| Hub là máy chủ MCP Streamable HTTP ở `127.0.0.1:7777/mcp`, viết bằng Rust (rmcp) | có |
| Không cần WebSocket. Agent gọi Hub qua MCP; giao diện và Hub nói chuyện qua lệnh và sự kiện Tauri | có (lệnh Tauri `api`); sự kiện Tauri chưa, giao diện hỏi lại định kỳ |
| Mỗi app bật kết nối một lần; Hub ghi cấu hình MCP của app (Claude Code, Antigravity) kèm token | có (#27): Hub tự ghi cấu hình Antigravity. Claude Code: người dùng bấm nút ở màn Connections thì app chạy `claude mcp add --scope user` (đã có mục `strix` thì `mcp remove` rồi thêm lại); không tự chạy lúc khởi động, không sửa thẳng `~/.claude.json`, không có route `/api`. `strix setup` và màn Connections vẫn in lệnh để copy |
| Bỏ Claude Desktop: chỉ Claude Code và Antigravity, nên không cần cầu nối stdio `strix-mcp.exe` | có |
| Token cục bộ ở `%LOCALAPPDATA%\Strix\token`; request không có token bị từ chối; request có header `Origin` (từ trình duyệt) bị từ chối | có |
| Agent được nhận ra bằng `member_key` mà `hub_join` trả về, không dựa vào phiên MCP (bản MCP 2026-07-28 bỏ phiên). Mọi công cụ khác đều cần `member_key` | có |
| Vào lại phòng: gọi `hub_join` với `member_key` cũ, giữ vai và tin chưa đọc | có |

## Phòng, vai, quyền

| Quyết định | Bản |
|---|---|
| Tạo phòng bằng một ô soạn việc giống ô tạo việc của app Claude: mô tả việc, menu thư mục (tìm, gần đây, mở thư mục) và chế độ. Không chọn đội agent, không có ô tên phòng: tên lấy từ việc, thư ký có thể đặt lại. Agent được thêm sau khi vào phòng. Ô tìm lọc thư mục gần đây theo tên hoặc đường dẫn, Enter chọn kết quả đầu, Esc đóng (#26) | có (tên lấy từ việc; ô tìm thư mục #26) |
| Thêm agent: popup gọn trong phòng, chọn nhà cung cấp (Claude hoặc Antigravity), vai, model và mức effort (Low, Med, High, XHigh, Max cho cả hai). Vẫn có lựa chọn "Invite a session instead" cho phiên bạn tự mở | có |
| Danh sách model: Claude dùng bí danh luôn trỏ bản mới nhất (sonnet, opus, haiku, fable); Antigravity đọc từ `agy models` (mặc định `default`). Nút làm mới đọc lại CLI và phiên bản của nó; danh sách lưu trong máy | có |
| Dự án là một thư mục; dự án được tạo khi chọn thư mục lúc tạo phòng. Bỏ mục "Thêm dự án từ thư mục" ở menu trái | có |
| Menu trái (#28): Pinned (phòng đã ghim, chỉ hiện khi có), Recent (các phòng còn lại, hoạt động mới nhất trước: tin cuối trong phòng hoặc lần người dùng tạo/nhắn), Projects (dự án của các phòng đang mở, xếp theo tên; mở ra thấy các phòng, gồm cả phòng đã ghim). Ghim bằng nút ghim cạnh tên phòng; chỉ người dùng ghim (`POST /api/rooms/{code}/pin`), không có công cụ MCP. Dùng cột `rooms.pinned` có sẵn, không đổi lược đồ. Phòng đã đóng không hiện và không ghim được. Trạng thái mở/đóng dự án chỉ giữ trong phiên app | có (#28) |
| Vai mẫu: Architect, Coder, Reviewer, Tester, Thư ký; thêm vai từ thư viện hoặc tự viết. Thư viện (#25) là dữ liệu trong Hub: Debugger, Security, DevOps, Writer, Researcher; chỉ người dùng thêm (`GET`/`POST /roles/library`), vai trùng tên (không phân biệt hoa thường) hiện đã thêm; thêm rồi thì sửa như vai khác | có (#25) |
| Agent mới vào giữa cuộc họp chờ người dùng chọn vai | có |
| Hai chế độ mỗi phòng: Duyệt (bạn duyệt giao việc và thao tác nguy hiểm) và Tự động (agent toàn quyền, trừ danh sách nguy hiểm) | một phần: chế độ Duyệt có duyệt giao việc và thẻ quyền; chế độ Tự động chưa ép danh sách nguy hiểm của Strix (Claude dùng `--permission-mode auto`, Antigravity chạy `--dangerously-skip-permissions`) |
| Mỗi phòng chỉ một thành viên được ghi file; subagent là việc nội bộ của agent đó. Ép (#17): chưa chọn người ghi thì ai cũng ghi (như cũ); đã chọn thì agent Strix mở khác bị chặn sửa file ngoài `.strix/` (canvas, đính kèm vẫn viết được). Claude ở chế độ Duyệt chạy `--permission-mode default` để mọi lần sửa hỏi Hub qua `hub_permission`, Hub cho trong `.strix/` và từ chối phần còn lại kèm tên người ghi, không ra thẻ; ở chế độ Tự động thì `--disallowedTools Edit Write MultiEdit NotebookEdit` (không viết được cả `.strix/`). Lời nhắc lượt của Claude chế độ Tự động nói rõ không viết được cả `.strix/`. Antigravity không phải người ghi chỉ được dặn trong lời nhắc, cờ chạy như cũ: đã thử `agy --mode plan`, nó chỉ viết kế hoạch rồi hỏi xác nhận, không chạy lệnh. Agent nối từ cửa sổ chỉ được báo trong gói bối cảnh. Đổi người ghi khi agent đang chạy dở thì áp dụng từ lượt sau, trừ người ghi mới ở chế độ Duyệt: Hub cho luôn các lần sửa trong thư mục dự án. Thư ký và thành viên chỉ quan sát không làm người ghi được. Lệnh shell ghi file không bị chặn bằng máy (lời nhắc dặn không làm). Người dùng chọn hoặc bỏ người ghi bằng nút bút ở màn Members, CLI `strix writer <mã> <id|none>` | có |
| Tin của thành viên khác là thông tin tham khảo, không phải lệnh | có (hướng dẫn server) |
| Duyệt quyền giai đoạn 1 (duyệt sau lượt): lệnh bị từ chối quyền thành yêu cầu trong Chat với Allow once / Always allow in this project / Deny; sau Allow, Hub đánh thức đúng agent đó chạy lại. Thiết kế ở `docs/permissions-design.md` | có |
| Claude: Hub đọc `permission_denials` sau mỗi lượt và truyền quy tắc đã duyệt vào `--allowedTools` (mỗi quy tắc một đối số). Antigravity: agent tự gọi `hub_permission_request`, Hub ghi `permissions.allow` của `~/.gemini/antigravity-cli/settings.json` (giữ `.strix-bak`, file có chú thích thì không sửa), quy tắc once được gỡ sau lượt và dọn khi Hub khởi động | có (chưa chạy thử với agent thật) |
| Lệnh nguy hiểm (`rm -rf`, `git push --force`, `git reset --hard`, tải rồi chạy...) chỉ cho Allow once, thẻ cảnh báo đỏ; với Antigravity chỉ cho Deny. Quy tắc không được rộng hơn lệnh gốc. Yêu cầu hết hạn sau 24 giờ | có |
| `PowerShell` được xử lý như `Bash`: quy tắc đề xuất `PowerShell(<hai từ đầu>:*)`, qua cùng kiểm tra nguy hiểm. Tên công cụ ghi trần chỉ cho công cụ chỉ đọc (`WebFetch`, `WebSearch`, `Read`, `Glob`, `Grep`...) và công cụ MCP cụ thể; `PowerShell`, `Bash`, `Edit`... trần là quá rộng. Migration v9 thu hồi quy tắc trần có sẵn và báo vào phòng | có |
| Tiền tố có biến thể nguy hiểm (`git push/reset/clean/checkout/branch/rebase`, `rm`, `rmdir`, `rd`, `del`, `erase`, `Remove-Item`, `ri`, `npm publish`, `cargo publish`): quy tắc đề xuất khớp đúng nguyên lệnh, không có `:*`. Người dùng tự sửa thành quy tắc có wildcard phủ các tiền tố này (`git push:*`, `git:*`...) thì chỉ cho Allow once (kể cả lệnh có `*` thật như `rm *.log`). Migration v10 thu hồi quy tắc Always kiểu này đã lưu và báo vào phòng. Antigravity chỉ nhận tên lệnh (`command(git)`) nên quy tắc Bash đã chuyển vẫn rộng hơn lệnh gốc | có (Claude); Antigravity chưa |
| Nhận diện lệnh ghép bỏ qua ký tự trong nháy: `git commit -m "<message>"` đề xuất `Bash(git commit:*)`. Trong nháy kép `$(...)` và backtick vẫn tính là ghép; nháy không đóng cũng là ghép. Quy tắc khớp nguyên lệnh giữ đúng khoảng trắng | có |
| Lệnh ghép (`|`, `;`, `&&`, `||`, `&`, xuống dòng) được tách thành từng đoạn, mỗi đoạn một quy tắc; thẻ có ô chọn và ô sửa cho từng quy tắc. Chuyển hướng (`2>&1`, `> file`, `< in`) không thành quy tắc riêng. Đoạn đã có quy tắc Always của dự án bao phủ thì không đề xuất lại. Không tách an toàn được (vòng lặp, điều kiện, `$(...)`, backtick, heredoc, nhóm `{}`/`()`) thì giữ khớp nguyên văn và chỉ cho Allow once. Nhiều quy tắc lưu trong cột `rule` có sẵn, mỗi dòng một cái, không đổi lược đồ | có (chưa chạy thử với agent thật) |
| Quyền chỉ có hiệu lực ở lượt bắt đầu sau lúc duyệt (P5). Quy tắc của lượt được đọc lại ngay trước khi mở tiến trình (sau khi chờ chỗ chạy). Duyệt một thẻ mà agent còn thẻ khác đang chờ thì lượt kế lùi 5 giây (`members.wake_after`) để gom các lần duyệt; thẻ cuối thì chạy ngay. Yêu cầu đang chờ gộp theo (agent, công cụ, quy tắc). Quy tắc once bị tiêu ở lượt đầu tiên mang nó (Hub không biết lượt có chạy lệnh đó không). Tin cấp quyền dặn agent đang giữa lượt đừng thử lại mà dừng lượt; sau lượt, quy tắc cấp cho agent mà lượt không mang theo thì Hub gửi tin mới gọi lượt sau (nếu agent đã đọc tin cấp quyền giữa lượt). Lệnh nguy hiểm gộp vào thẻ thường thì thẻ chuyển đỏ. Thẻ chờ quá 24 giờ chưa quét không gộp yêu cầu mới và không làm lùi lượt. Log Hub ghi các quy tắc của mỗi lượt | có |
| Tin quyền vào phòng (cấp, từ chối, gọi lại sau lượt) cắt mỗi quy tắc còn 60 ký tự như dòng "xin quyền" (P6). Thẻ đang chờ báo đỏ khi quy tắc đề xuất đã được quy tắc Always của dự án bao phủ: lệnh vẫn bị chặn tức là quy tắc đó không có hiệu lực. Tính lúc liệt kê thẻ (`already_allowed`), không đổi lược đồ | có |
| Duyệt quyền trong lượt (giai đoạn 2): agent Claude do Strix mở chạy với `--permission-prompt-tool mcp__strix__hub_permission`. Cần quyền thì Claude Code gọi Hub; quy tắc Always của dự án đã bao phủ (lệnh không nguy hiểm) thì cho luôn, không thì Hub ghi hoặc gom vào thẻ quyền và giữ lần gọi tới 5 phút. Người dùng bấm trong lúc đó thì lượt chạy tiếp ngay (quyền một lần dùng luôn, không gọi lượt mới); quá 5 phút thì trả từ chối kèm lời dặn dừng lượt, thẻ vẫn mở và duyệt sau thì đánh thức như giai đoạn 1. Agent được nhận ra qua header `x-strix-member` trong cấu hình MCP riêng mỗi agent (`agent-mcp-<id>.json`, chỉ có trong lúc lượt chạy). Lệnh người dùng đã quyết trong lượt không bị mở lại thẻ từ `permission_denials` sau lượt. Strix đặt `MCP_TOOL_TIMEOUT` và `CLAUDE_CODE_MCP_AUTO_BACKGROUND_MS` (6 phút) để Claude Code không bỏ lần chờ sau 2 phút. Lượt đang chờ vẫn chiếm một suất chạy và đồng hồ 20 phút. Antigravity vẫn theo giai đoạn 1 | có (đã chạy thử với Claude Code 2.1.337) |
| Phạm vi Always theo vai, thêm bên cạnh Always theo dự án (#12): thẻ quyền của agent Claude đã có vai có thêm nút "Always allow for <vai>" (API `decision: "always_role"`, CLI `strix allow <id> role`). Quy tắc lưu kèm `permission_rules.role_id` (NULL = cả dự án, như cũ) và chỉ áp cho agent đang giữ vai đó lúc nạp lượt, lúc hỏi quyền trong lượt và lúc xét thẻ đã được phép. Đổi vai thì lượt sau theo vai mới. Xoá vai thì quy tắc của vai bị xoá theo, không nới ra thành quy tắc cả dự án. Đã có quy tắc cả dự án thì cấp theo vai không thêm dòng. Antigravity không có (quy tắc ghi vào file dùng chung cả máy). Danh sách quy tắc ghi rõ vai. Migration v11 | có (Claude); Antigravity không áp dụng |

## Tin nhắn và tiết kiệm token

| Quyết định | Bản |
|---|---|
| Agent nói với nhau dạng gọn: PLAN, DONE, WIP, ASK, BLOCKED; nêu việc, file, `@vai`. Không dán code, ghi vào file và gửi đường dẫn | có (hướng dẫn server) |
| Chỉ đánh thức người được gọi `@vai`, người được trả lời, hoặc người nhận giao việc. Tin người dùng không gọi tên đánh thức cả phòng. Người khác đọc tin ở lượt sau | có |
| Tin tối đa khoảng 1.500 token; dài hơn bị trả lại | có |
| Giới hạn số lượt gửi tin mỗi giờ của mỗi agent (mặc định 30) | có |
| Gói bối cảnh khi vào phòng hoặc được đánh thức: hướng dẫn vai, trí nhớ dự án, tóm tắt, ghi chú mở, tin mới trong ngân sách 8.000 token. Tóm tắt và trí nhớ chỉ gửi lại khi đã đổi | có |
| Gom tin 20 đến 30 giây rồi mới đánh thức một lần. Agent Strix mở (#16): tin của agent khác chỉ đánh thức sau 20 s (`AGENT_BATCH_SECS`), các tin tới trong lúc đó vào chung một lượt; tin của người dùng và của Hub (cấp quyền...) đánh thức ngay | có |
| Phiên quá lớn thì mở phiên mới với gói bối cảnh thay vì `--resume` (#15). Cỡ phiên lưu ở `members.session_tokens`: Claude lấy `usage` của lời gọi cuối trong transcript `~/.claude/projects/*/<phiên>.jsonl` (cỡ ngữ cảnh thật, tự nhỏ lại sau khi Claude Code thu gọn), không đọc được thì cộng phần mới của lượt theo `usage` trong kết quả JSON; Antigravity không báo nên mỗi lượt tính 10k. Từ 150k token (đổi bằng `STRIX_SESSION_TOKENS`) thì trước lượt kế Hub đặt phiên mới (Claude: id mới; Antigravity: bỏ `--conversation`), báo một dòng vào phòng, và `hub_read` trả đủ gói bối cảnh kèm các tin từ sau tóm tắt phòng. Nút Restart dùng cùng đường này nên cũng trả đủ gói | có (Antigravity chỉ ước lượng theo số lượt) |

## Bối cảnh và lưu trữ

| Quyết định | Bản |
|---|---|
| Hub giữ sự thật; không dựa vào context riêng trong phiên của agent | có |
| Năm lớp: tin chưa đọc, tóm tắt phòng, ghi chú phòng, trí nhớ dự án, lịch sử cũ (tìm bằng `hub_search`, FTS5 bỏ dấu) | có |
| Trí nhớ dự án do agent đề xuất (`hub_remember`, `hub_forget`), người dùng duyệt | có |
| Xuất trí nhớ dự án (mục đang dùng, nhóm theo loại, giữ mã `m<id>`) ra `.strix/context.md` trong thư mục dự án, mỗi khi trí nhớ đổi và lúc Hub khởi động. File bị sửa tay hoặc có sẵn mà không do Strix ghi (so với `projects.memory_file_hash`) thì không ghi đè; xoá file để Strix ghi lại. Chưa có mục nào thì không tạo file. Strix không tự thêm file vào git hay `.gitignore` | có |
| Chỉ Hub ghi database. Không tự xoá nội dung trao đổi; chỉ dọn dòng inbox đã giao sau 14 ngày và yêu cầu quyền (mọi trạng thái) sau 90 ngày, lúc Hub khởi động rồi mỗi 6 giờ (`sweep_old_data`). Quy tắc tạo từ yêu cầu đã xoá vẫn giữ. Hub chưa lưu log ra file (log chỉ ra stdout), nên chưa có log để dọn | có |

## Thư ký

| Quyết định | Bản |
|---|---|
| Mỗi phòng có một thư ký: không nói trong phòng, không sửa file, viết bản tin tiếng Việt cho bạn và tóm tắt gọn cho agent (`hub_digest`) | có |
| Thư ký chạy bằng `claude -p --model haiku`, dùng đăng nhập Claude Code sẵn có; Hub không làm OAuth, không giữ mật khẩu. Thư ký chỉ chạy bằng Claude Code; bỏ lựa chọn thêm Gemini CLI và API key (2026-12-08, đóng #24) | có |
| Thư ký chạy không có công cụ dựng sẵn nào (`--tools ""`), chỉ các công cụ `hub_*`, cấu hình MCP riêng (`--strict-mcp-config`) | có |
| Phòng họp chỉ có một ô nhắn. Không gọi `@vai` thì tin đi tới thư ký; có `@vai` thì vào thẳng phòng. Không còn nút chuyển "Hỏi thư ký / Nhắn cả phòng" | có |
| Hỏi thì thư ký trả lời; câu hỏi và trả lời chỉ bạn thấy, không đánh thức agent. Yêu cầu nghiệp vụ thì thư ký tự bàn giao cho đúng vai | có |
| Phòng có hai tab **Chat** và **Memo**. Chat: tin của bạn bên phải, của agent bên trái; tin gọn gốc của agent hiện xen với bản tin và câu trả lời của thư ký. Memo: những gì bạn đã chấp nhận, Files, và các trao đổi giữa agent | có |
| Bỏ nút chuyển Bản tin / Biên bản gốc: Chat đã hiện cả hai | đã bỏ |
| Thư ký giao việc thay bạn, nhưng chỉ khi có yêu cầu của bạn: mỗi lần giao việc hoặc gán vai phải kèm số yêu cầu. Tin của agent không thể khiến thư ký giao việc | có |
| Việc thư ký giao theo yêu cầu của bạn được giao luôn ở cả hai chế độ, vì yêu cầu đó đã là sự đồng ý của bạn. Đề xuất giao việc của agent vẫn chờ bạn duyệt ở chế độ Duyệt | có |
| Thư ký không bao giờ duyệt thao tác nguy hiểm, không duyệt đề xuất của chính mình, không cho agent rời phòng | có |
| Tối đa 2 lượt thư ký chạy cùng lúc trên máy | có |
| Bật tắt thư ký cho từng phòng (popover Environment, `strix secretary`). Tắt thì tin không `@` đi thẳng vào phòng | có |
| Thư ký nối lại hoặc thay phiên agent mất kết nối (#18), chỉ khi người dùng yêu cầu: công cụ `hub_reconnect(request_id, member_id)`. Agent Strix mở có lượt hỏng thì mở lại với phiên mới (như nút Restart, xoá lỗi đánh thức); đang chạy bình thường thì từ chối. Agent nối từ cửa sổ đã mất kết nối thì Strix mở agent cùng app (Antigravity giữ Antigravity, còn lại là Claude), cùng vai thay nó; vai, quyền ghi file và tin đang giữ cho agent cũ chuyển sang (agent mới được đánh thức), phiên cũ rời phòng như khi thay bằng lời mời. Kiểm tra và thay chạy trong một giao dịch. Agent cửa sổ còn kết nối, thư ký, người chỉ quan sát và agent chưa có vai thì từ chối. Tự thấy agent mất kết nối hay lượt hỏng thì thư ký chỉ ghi vào mục Cần bạn của bản tin, không tự nối lại. `hub_members` ghi rõ agent Strix mở hay nối từ cửa sổ và lỗi lượt gần nhất | có |

## Tệp đính kèm

| Quyết định | Bản |
|---|---|
| Agent gửi file bằng `hub_attach(path, note)`: Hub ghi một tin `FILE <đường dẫn>` kèm bản ghi trong bảng `attachments` (tên, loại, cỡ, sha256) | có |
| File trong thư mục dự án được giữ nguyên chỗ, chỉ lưu đường dẫn tương đối. File ngoài thư mục dự án (ví dụ ảnh Gemini sinh ra) được chép vào `.strix/files/` trong dự án | có |
| Hub ghi `.strix/.gitignore` để file chép vào không lọt vào git; không sửa `.gitignore` của dự án | có |
| Tối đa 25 MB một file. Agent khác đọc file thẳng từ ổ đĩa theo đường dẫn, nên không cần công cụ `hub_open` | có |
| Giao diện: thẻ file trong Chat, mục Files trong Memo, xem markdown (Preview / Source) và ảnh (lightbox, zoom). API trả nội dung file với `Content-Security-Policy: sandbox` và `nosniff` | có |

## Canvas thiết kế

| Quyết định | Bản |
|---|---|
| Thiết kế là file HTML tự chứa trong `.strix/canvas/<page>/<Tên>.html` của thư mục dự án (gom chung `.strix/`, tránh đụng thư mục `canvas/` của dự án; không bị ignore nên vẫn vào git). Dự án cũ chỉ có `canvas/` ở gốc thì Hub vẫn đọc thư mục đó, cho tới khi có `.strix/canvas/`; hướng dẫn vai Designer mẫu chưa sửa tự chuyển sang đường dẫn mới. Mỗi thư mục con là một page, mỗi file là một artboard. Agent viết bằng công cụ sửa file của nó, không qua Hub, nên không tốn token truyền nội dung | có (quy ước, hướng dẫn server) |
| Không dùng máy ảo hay container: giao diện hiển thị mỗi artboard trong iframe `sandbox` không có `allow-same-origin`, không cho mạng ngoài | có |
| Bật canvas bằng nút icon trên header phòng: canvas mở thành bảng bên phải, chat thu lại khoảng 420px bên trái để vừa xem vừa trao đổi. Không làm tab Design riêng | có |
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
| Khi trạng thái PR đổi (CI lỗi hoặc qua, được duyệt, yêu cầu sửa, conflict, merge, đóng), Hub ghi một dòng sự kiện ngắn vào phòng. Agent đọc nó ở lượt sau, thư ký đưa vào bản tin | có |
| Giao diện: một nút icon nhánh trên header, có chấm màu theo trạng thái PR, mở popover Environment and changes (thư mục, nhánh, repo, Instructions, Memory, bật tắt thư ký, Context, Agents, Changes). Không hiện dòng nhánh/PR trên header vì rối | có |

## Thành viên mất kết nối

| Quyết định | Bản |
|---|---|
| Trạng thái: đang làm, đang nghe, ngủ, mất kết nối, đã thoát, lỗi đánh thức. Agent Strix mở: giữa các lượt là ngủ (`waiting`, UI "Asleep"); lượt hỏng giữ trạng thái ngủ và ghi `members.wake_error` (UI "Wake failed", chấm đỏ), lượt chạy được hoặc Restart thì xoá. "Mất kết nối" (`offline`) chỉ còn cho phiên nghe quá 2 phút không gọi Hub. Migration v12 | có (#16) |
| Phiên nghe trong cửa sổ quá 2 phút không gọi Hub là mất kết nối; Hub ghi dòng sự kiện. Gọi lại Hub thì tự trở lại | có |
| Tin gửi cho người mất kết nối được giữ tới khi họ quay về | có |
| Ba cách xử lý: mở lại phiên cũ, thay phiên mới (vai và quyền ghi file chuyển sang, phiên cũ rời phòng), cho rời phòng | có (thay bằng lời mời, cho rời phòng, mở lại phiên cũ bằng Resume, mở phiên mới bằng Restart hoặc nhờ thư ký) |
| Mở lại phiên cũ (#19), nút Resume (`POST /members/{id}/resume`), hiện khi agent mất kết nối hoặc lượt hỏng. Agent Strix mở: dừng lượt đang chạy nếu có, xoá lỗi đánh thức và thời gian chờ thử lại, giữ id phiên nên lượt sau chạy `--resume`/`--conversation` và nhớ việc đang làm; dòng sự kiện "được mở lại" đánh thức agent nên nó chạy ngay, kể cả khi không còn tin chờ. Lượt bắt đầu trước lần mở lại mà hỏng thì không ghi lỗi, không lùi lượt sau. Chưa có phiên thì lượt sau mở phiên mới. Agent nối từ cửa sổ: Strix không mở được cửa sổ đó, nên đưa lời nhắn có `room_url` và `member_key` để dán vào cửa sổ cũ (hoặc mới); agent vào lại đúng thành viên cũ, giữ vai và tin đang giữ. Restart và Resume đều bỏ thời gian chờ thử lại trong vòng agent | có |
| Không làm panel xem terminal của agent: bản tin thư ký và dải duyệt đã đủ; quá rườm rà so với lợi ích | đã bỏ |

## Tài nguyên máy

| Quyết định | Bản |
|---|---|
| Agent chạy nền ngủ giữa các lượt, không giữ tiến trình | có |
| Giới hạn số lượt chạy cùng lúc (thư ký 2, agent 3), xếp hàng phần còn lại | có |
| Phiên cửa sổ không được gọi quá 15 phút: gợi ý đóng và chuyển sang ngủ. "Không được gọi" nghĩa là phiên cửa sổ cứ lặp `hub_wait` mà không có tin đánh thức và không dùng công cụ nào khác hơn 15 phút (vòng chờ đứt quá 2 phút thì tính lại). Khi đó `hub_wait` bảo agent ngừng nghe và báo người dùng có thể đóng cửa sổ, phòng có một dòng sự kiện, thành viên hiện ngủ (`waiting` kèm `members.slept_at`, UI "Asleep") thay vì mất kết nối; tin vẫn được giữ. Gọi lại Hub hoặc vào lại bằng Resume thì bình thường và đồng hồ tính lại; Resume, thay phiên (kể cả nhờ thư ký) và cho rời phòng vẫn dùng được. Không áp dụng cho agent Strix mở, thư ký, người chỉ quan sát, agent chưa có vai, agent đang chờ duyệt quyền, hoặc có đề xuất giao việc chờ duyệt (do nó gửi hay gửi tới vai của nó). Agent vừa gửi tin gọi đồng đội, giao việc, ASK hoặc BLOCKED thì được chờ trả lời tới 1 giờ. Migration v13 | có (#20) |
| Job Object: trần RAM mỗi tiến trình, tắt Hub thì tắt hết tiến trình con. Chỉ Windows: mỗi lượt agent và thư ký nằm trong một job riêng, tạo ở trạng thái treo rồi gán job mới cho chạy để không sót tiến trình con. Lượt kết thúc vì bất cứ lý do gì (xong, quá giờ, Restart, Resume, xoá khỏi phòng, Hub tắt hay chết) thì cả cây bị tắt, kể cả tiến trình agent để chạy nền. Lượt tính là xong khi tiến trình chính thoát, không đợi tiến trình cháu còn giữ stdout. Trần mặc định 8192 MB bộ nhớ cấp phát mỗi tiến trình, đổi bằng `STRIX_MEM_LIMIT_MB` (`off` hoặc `0` là bỏ trần, job vẫn giữ). Lượt hỏng mà có tiến trình chạm trần thì lỗi ghi rõ. Không tạo hay gán được job thì ghi log và vẫn chạy lượt | có (#21) |
| RAM trống dưới khoảng 15%: tạm dừng đánh thức, báo bạn. Chỉ Windows (`GlobalMemoryStatusEx`, RAM vật lý còn trống trên tổng). Dưới ngưỡng thì vòng agent và vòng thư ký không mở lượt mới, kể cả lượt đang xếp hàng chờ chỗ; lượt đang chạy vẫn tiếp tục; tin và yêu cầu được giữ, không tính lỗi, không lùi lượt. Trống từ ngưỡng cộng 5 điểm (mặc định 20%) thì tự chạy lại. Phòng có agent hoặc thư ký đang phải chờ nhận một dòng sự kiện mỗi đợt tạm dừng và một dòng khi chạy lại, không đánh thức ai; giao diện hiện dải cảnh báo trong phòng. Đổi ngưỡng bằng `STRIX_MEM_MIN_FREE_PCT` (`off` hoặc `0` là không canh) | có (#22) |
| `agy -p` có báo lỗi treo khi không có terminal (google-antigravity/antigravity-cli#318). Strix đặt `--print-timeout` bằng hạn của lượt để không treo mãi. Đã thử `agy` 1.5.25 trên Windows 11 đúng kiểu Strix gọi (không console, stdin null, output qua pipe, `--output-format json`): 3 lượt mới, 1 lượt `--conversation` và 1 lượt trong Job Object (`proctree::spawn`, thử cả `claude -p`) đều thoát, không treo, nên không dùng ConPTY; lượt dài chưa thử. Ở lượt không có `--dangerously-skip-permissions`, lệnh cần quyền bị agy tự từ chối: vẫn `SUCCESS`, `response` rỗng, kèm `denied_actions`; Strix chưa đọc phần này | đã kiểm tra (#23) |

## Thứ tự làm

1. Hub, máy chủ MCP, SQLite, lệnh `strix`, trạng thái kết nối, thay phiên, thư ký, tệp đính kèm, canvas, nhánh git và PR (đã xong).
2. Giao diện Tauri: Phòng mới, Phòng họp (Chat, Memo, canvas bên cạnh), Thành viên, Vai, Kết nối (đã có).
3. Strix tự mở agent Claude và Antigravity, đánh thức bằng `--resume` / `--conversation` (đã xong). Job Object trên Windows (đã xong). Canh RAM trên Windows (đã xong).
4. Vai trò (đã có màn Roles), ghim, gần đây, dự án ở menu trái (đã xong, #28).
5. Trình cài đặt (đã cấu hình NSIS và MSI) và ký số (chưa, #29).
