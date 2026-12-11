# Thiết kế: duyệt cấp quyền cho agent ngay trên Strix (r29)

Trạng thái: giai đoạn 1 đã code (2026-12-06); giai đoạn 2 đã code (2026-12-07, issue #11), xem mục "Luồng giai đoạn 2". Người viết: Architect, 2026-12-05.

## Vấn đề

Agent do Strix mở chạy `claude -p` / `agy -p` không có người ngồi trước terminal. Lệnh nằm ngoài quyền (ví dụ `npx tsc`, `git commit`, `cargo test`) bị từ chối ngay, agent chỉ báo BLOCKED (#20, #29) và người dùng phải tự sửa `.claude/settings.json` rồi giao lại việc. Cần: agent bị chặn → yêu cầu hiện trong Strix → người dùng Allow / Deny → agent làm tiếp.

## Hướng chọn: hai giai đoạn

**Giai đoạn 1 (làm trước): duyệt sau lượt, chạy lại lượt.** Không chặn tiến trình, hợp với mô hình "mỗi lượt một tiến trình rồi thoát" đang có.

**Giai đoạn 2 (đã làm 2026-12-07): duyệt trong lượt cho Claude** bằng `--permission-prompt-tool mcp__strix__hub_permission`: Claude Code gọi công cụ MCP này mỗi khi cần quyền, Hub giữ request tới khi người dùng bấm, trả `{"behavior":"allow","updatedInput":...}` hoặc `{"behavior":"deny","message":...}`.

Lý do làm giai đoạn 1 trước: request bị giữ chiếm một trong 3 suất lượt (agents.rs `MAX_PARALLEL`) và đồng hồ 20 phút (`TURN_TIMEOUT`) trong lúc người dùng vắng; còn phải lo hạn chờ công cụ MCP của Claude Code và việc nhận ra agent nào đang hỏi (input của prompt tool không có `member_key`). Giai đoạn 1 không gặp mấy chuyện đó, đổi lại tốn thêm một lượt chạy lại.

## Luồng giai đoạn 1

1. Lượt Claude kết thúc. Kết quả `--output-format json` có mảng `permission_denials` (`tool_name`, `tool_input`). Hub đọc ở chỗ đang parse kết quả (agents.rs:740) và tạo một **yêu cầu quyền** cho mỗi lệnh bị từ chối (gộp các lệnh trùng nhau).
   - Antigravity không có trường này. Agent tự gọi công cụ mới `hub_permission_request(member_key, tool, command, reason)` (hướng dẫn server ghi rõ: bị từ chối quyền thì gọi công cụ này, đừng chỉ báo BLOCKED). Claude cũng dùng được công cụ này khi muốn xin trước.
2. Hub đề xuất một **quy tắc** từ lệnh: `Bash` + `npx tsc --noEmit` → `Bash(npx tsc:*)` (hai từ đầu); Edit/Write ngoài thư mục → đường dẫn cụ thể. Người dùng sửa được quy tắc trước khi duyệt.
3. Phòng nhận một dòng sự kiện ngắn ("Coder xin quyền: npx tsc"). Agent khác không bị đánh thức.
4. Giao diện hiện thẻ trong Chat (giống thẻ duyệt giao việc) với các nút **Allow once**, **Always allow in this project**, **Deny**. Header phòng và menu trái có số yêu cầu đang chờ; thành viên hiện trạng thái "Waiting for permission".
5. Khi người dùng bấm:
   - Allow once: quy tắc chỉ dùng cho lượt kế tiếp của agent đó.
   - Always: lưu vào `permission_rules` của dự án, dùng cho mọi agent của dự án từ đó về sau.
   - Deny: kèm lý do tuỳ chọn, gửi agent như một tin.
   Sau Allow, Hub đánh thức agent với tin "Đã cấp quyền `Bash(npx tsc:*)`, chạy lại bước bị chặn".
6. Lượt sau Hub truyền quy tắc vào lệnh:
   - Claude: thêm vào `--allowedTools` (hiện chỉ có `mcp__strix`, agents.rs:668). Không sửa file nào của người dùng.
   - Antigravity: **đã chốt (r32): Strix được ghi `permissions.allow` của `~/.gemini/antigravity-cli/settings.json`**, dùng lại cách `merge_agy_permissions` đang làm (giữ `.strix-bak` lần đầu, file có chú thích thì không sửa mà báo lỗi trên thẻ). Cú pháp quy tắc agy là `command(<tên lệnh>)`, ví dụ `command(npx)`; Hub tự chuyển từ quy tắc kiểu Claude và hiện bản agy trên thẻ để người dùng thấy đúng cái sẽ được ghi.
     - Always: ghi vào file và giữ. Thu hồi trên giao diện thì xoá khỏi file.
     - Allow once: ghi ngay trước lượt kế tiếp của agent đó, xoá ngay sau lượt (kể cả khi lượt hỏng hoặc hết giờ, nên xoá trong nhánh dọn dẹp của vòng chạy). Khi Hub khởi động, xoá các quy tắc once còn sót lại.
     - Strix chỉ xoá quy tắc do chính nó thêm: lưu từng quy tắc đã ghi vào `permission_rules` (cột `provider='antigravity'`, `scope`). Không đụng tới quy tắc người dùng tự viết, kể cả khi trùng chữ: nếu quy tắc đã có sẵn trước khi Strix ghi thì đánh dấu `preexisting=1` và không bao giờ xoá.
     - File dùng chung cho cả máy, nên quy tắc có hiệu lực với mọi phiên agy, không chỉ dự án này. Thẻ duyệt và mục Permissions ghi rõ "applies to all Antigravity sessions on this computer".
     - Ghi file có khoá (một mutex trong Hub) để hai lượt agy không ghi đè nhau. Tối đa 3 lượt chạy cùng lúc, nên có thể có lượt agy khác thấy được quy tắc once trong khoảng ngắn đó; chấp nhận được, và đã ghi vào phần An toàn.

Chế độ Tự động: Claude chạy `--permission-mode auto`, agy chạy `--dangerously-skip-permissions`, nên hiếm khi có yêu cầu. Luồng vẫn bật cho những gì còn bị chặn.

## An toàn

- Chỉ người dùng duyệt, qua API của giao diện (có token, chặn `Origin`). Agent không có công cụ duyệt. Tin của agent không tạo ra quyền: `hub_permission_request` chỉ tạo yêu cầu.
- Có danh sách nguy hiểm (`rm -rf`, `git push --force`, `git reset --hard`, `del /s`, `format`, `Remove-Item -Recurse`, lệnh tải rồi chạy như `curl ... | sh`, `iwr ... | iex`): chỉ cho Allow once, không có Always, và thẻ hiện cảnh báo đỏ. Đây cũng là "danh sách nguy hiểm" của chế độ Duyệt mà decisions.md nhắc tới nhưng chưa làm.
- Quy tắc đề xuất không được rộng hơn lệnh gốc: không đề xuất `Bash(*)` hay `Bash(npx:*)`.
- Antigravity: quy tắc nằm trong file dùng chung cả máy, nên trong lúc một lượt có Allow once đang chạy, lượt agy khác (phòng khác, hoặc phiên agy người dùng tự mở) cũng dùng được quy tắc đó. Lệnh nguy hiểm vì vậy **không bao giờ được ghi vào file agy**: với agy, thẻ lệnh nguy hiểm chỉ có Deny, và gợi ý người dùng tự chạy lệnh đó.
- Yêu cầu hết hạn sau 24 giờ (`expired`). Bản ghi giữ 90 ngày, khớp quyết định dọn dữ liệu sẵn có.

## Thay đổi cần làm

### crates/hub
- `db.rs`: thêm migration với hai bảng:
  - `permission_requests(id, room_id, member_id, provider, tool_name, input_json, rule, dangerous, status[pending|approved_once|approved_always|denied|expired], decided_note, created_at, decided_at)`
  - `permission_rules(id, project_id, provider, rule, scope[once|always], member_id, preexisting, created_at, created_from_request)`. Với agy, `rule` là chuỗi đúng như đã ghi vào settings.json.
- `agents.rs`:
  - parse `permission_denials` ở agents.rs:740 rồi gọi `hub.add_permission_requests`;
  - `build_command` nối các quy tắc của dự án và quy tắc once còn chờ vào `--allowedTools`;
  - đánh dấu quy tắc once đã dùng sau lượt;
  - `add_agy_rule(rule) -> preexisting: bool` và `remove_agy_rule(rule)`, cùng logic với `merge_agy_permissions` (giữ `.strix-bak`, file có chú thích thì báo lỗi), có mutex. Ghi quy tắc once trước khi spawn agy, xoá trong nhánh dọn dẹp sau lượt. Khi Hub khởi động thì dọn các quy tắc once còn sót. Unit test cho thêm/xoá, quy tắc có sẵn, file có chú thích.
- `hub.rs`:
  - `add_permission_requests`, `permission_requests(code)`, `decide_permission(id, decision, rule, note)`, `permission_rules(project)`, `revoke_rule(id)`;
  - `suggest_rule(tool, input)` và `is_dangerous(cmd)`, kèm unit test;
  - sự kiện phòng, rồi wake agent sau khi duyệt.
- `mcp.rs`: công cụ `hub_permission_request`; bổ sung hướng dẫn server.
- `api.rs`:
  - `GET /rooms/{code}/permissions`;
  - `POST /permissions/{id}` với `{decision: "once"|"always"|"deny", rule?, note?}`;
  - `GET /projects/{id}/permission-rules`, `DELETE /permission-rules/{id}`;
  - thêm số yêu cầu đang chờ vào `/rooms` và `/env`.
- `tests/agents.rs`: test `--allowedTools` có quy tắc, và test parse `permission_denials` từ JSON mẫu.

### src
- `lib/api.ts`: type `PermissionRequest`, `PermissionRule` và các hàm gọi API.
- `workspace/Chat.tsx`: thẻ yêu cầu quyền xen trong dòng tin; ô quy tắc sửa được; ba nút; cảnh báo nếu nguy hiểm.
- `workspace/Room.tsx` và `navigator/Nav.tsx`: số yêu cầu đang chờ.
- `inspector/Members.tsx`: trạng thái "Waiting for permission".
- `inspector/EnvPopover.tsx` (mục mới "Permissions") hoặc `workspace/Connections.tsx`: xem và thu hồi quy tắc của dự án. Đề xuất đặt ở EnvPopover vì quy tắc theo dự án; Connections chỉ ghi chú cho agy rằng có quy tắc toàn máy.
- Không cần sửa `src-tauri`: lệnh `api` chuyển tiếp chung.

### docs
- decisions.md: thêm mục "Quyền" khi thiết kế được duyệt.

## Luồng giai đoạn 2

1. Mỗi lượt Claude, Hub ghi `agent-mcp-<member_id>-<nonce>.json` (tạo độc quyền sau khi dựng lệnh, guard xoá khi lượt kết thúc; cấu hình MCP chung cộng header `x-strix-member: <member_key>`) và chạy `claude` với `--permission-prompt-tool mcp__strix__hub_permission`.
2. Claude Code cần quyền thì gọi `hub_permission(tool_name, input)`. Hub đọc `member_key` từ header.
   - Lệnh không nguy hiểm mà quy tắc Always của dự án đã bao phủ (được duyệt sau lúc lượt bắt đầu): cho luôn, không tạo thẻ.
   - Còn lại: ghi thẻ quyền như giai đoạn 1 (hoặc gom vào thẻ đang chờ cùng lệnh, cùng quy tắc) rồi giữ lần gọi.
3. Người dùng bấm trong 5 phút (`PERMISSION_PROMPT_WAIT`): Hub trả thẳng `allow` (kèm `updatedInput` nguyên bản) hoặc `deny` kèm ghi chú. Quyền một lần được đánh dấu đã dùng; không ghi tin đánh thức, chỉ ghi dòng sự kiện vào phòng; sau lượt không gửi tin "được cấp lúc lượt trước đang chạy".
4. Quá 5 phút: trả `deny` dặn agent gọi `hub_status(done)` rồi dừng lượt. Thẻ vẫn mở; duyệt sau thì đi đường giai đoạn 1 (đánh thức, lượt mới mang quy tắc).
5. Claude Code mặc định đẩy lời gọi MCP quá 2 phút ra nền và ở chế độ `-p` thì mất kết quả, nên Hub đặt `MCP_TOOL_TIMEOUT` và `CLAUDE_CODE_MCP_AUTO_BACKGROUND_MS` bằng 6 phút cho tiến trình agent.

Đánh đổi đã chấp nhận: lượt đang chờ chiếm một trong 3 suất chạy và đồng hồ 20 phút, tối đa 5 phút mỗi lần hỏi. Không đo trước độ trễ duyệt vì hạn chờ giữ trường hợp xấu nhất bằng giai đoạn 1. Antigravity không có cơ chế tương tự nên vẫn theo giai đoạn 1.

## Đã phản biện

- Giả định dễ sai nhất: `permission_denials` có đủ `tool_input` ở bản Claude Code đang cài. Nếu thiếu, giai đoạn 1 của Claude dựa vào agent tự gọi `hub_permission_request`. Coder kiểm tra bằng một lượt thử trước khi làm UI.
- Pre-mortem: (a) lượt chạy lại tốn token: chỉ đánh thức một agent, gói bối cảnh vẫn trong ngân sách 8.000; (b) quy tắc Always quá rộng làm hỏng chế độ Duyệt: có danh sách nguy hiểm và quy tắc không rộng hơn lệnh gốc; (c) ghi nhầm file cấu hình agy: giữ `.strix-bak`, gặp file có chú thích thì bỏ qua, như cách đang làm.
- Phương án ngược lại: ghi thẳng vào `.claude/settings.local.json` của dự án. Không chọn vì đụng file của người dùng và không thu hồi gọn được; `--allowedTools` theo từng lượt sạch hơn.
- Giai đoạn 2 (duyệt trong lượt) để sau, khi giai đoạn 1 đã chạy và đo được độ trễ người dùng duyệt.

## Quyết định đã chốt

1. (r32) Strix được ghi `~/.gemini/antigravity-cli/settings.json` cho quy tắc của Antigravity, cả Allow once lẫn Always, theo cách nêu ở bước 6. Không dùng `--dangerously-skip-permissions` để thay cho việc duyệt.

## Câu hỏi mở (cho người dùng)

Nếu chưa có câu trả lời, Coder làm theo phương án đề xuất ở mỗi câu.

2. Phạm vi của "Always": theo dự án (đề xuất), hay theo vai (ví dụ chỉ Coder được `git commit`)? Theo vai chặt hơn nhưng giao diện rối hơn.
3. Sau khi duyệt, tự đánh thức agent chạy lại ngay (đề xuất), hay chờ người dùng nhắn?
4. Có làm giai đoạn 2 không? Nếu có, chấp nhận một lượt đang chờ duyệt chiếm suất chạy và đồng hồ 20 phút.

## Nhận xét sau PR #3 (Architect, 2026-12-06)

Dựa trên code `crates/hub/src/permissions.rs` và các yêu cầu quyền thật trong phòng t8dn (tin #49–#82). Xếp theo mức nghiêm trọng.

### P1. Công cụ PowerShell được duyệt cả công cụ (lỗ hổng, sửa trước khi merge)
`suggest_rule` chỉ xử lý `Bash` và các công cụ sửa file; công cụ khác trả về tên trần. `rule_too_broad` không có `PowerShell` trong danh sách, nên thẻ đề xuất `PowerShell` và người dùng đã duyệt (#75, #82). Duyệt như vậy tương đương `Bash(*)`: agent chạy được mọi lệnh PowerShell, kể cả `Remove-Item -Recurse`, và vượt luôn danh sách nguy hiểm.
Sửa:
- Coi `PowerShell` như `Bash`: đề xuất `PowerShell(<hai từ đầu>:*)`, chạy qua cùng kiểm tra nguy hiểm.
- `rule_too_broad`: coi mọi tên công cụ chạy lệnh mà ghi trần là quá rộng (`Bash`, `PowerShell`, cùng các công cụ sửa file đã có). Hướng tổng quát hơn: chỉ cho tên trần với công cụ chỉ đọc (`WebFetch`, `WebSearch`...).
- Migration dọn dữ liệu: quy tắc `PowerShell` trần đang có trong `permission_rules` thì đánh dấu thu hồi và báo người dùng.

### P2. `git push:*`, `git reset:*`, `git clean:*` mở đường cho lệnh nguy hiểm (#90, Coder đã nêu)
Claude khớp quy tắc theo tiền tố, nên Always `Bash(git push:*)` cũng cho `git push --force` chạy mà không hỏi.
Sửa: lập danh sách "tiền tố có biến thể nguy hiểm": `git push`, `git reset`, `git clean`, `git checkout`, `git branch`, `git rebase`, `rm`, `del`, `Remove-Item`, `npm publish`, `cargo publish`. Với các tiền tố này:
- quy tắc đề xuất khớp đúng nguyên lệnh, không có `:*`;
- khi người dùng tự sửa thành `<tiền tố>:*` thì `decide_permission` chỉ cho Allow once.
Test: `git push origin main` đề xuất `Bash(git push origin main)`; Always với `Bash(git push:*)` bị từ chối.

### P3. Quy tắc đề xuất cho lệnh ghép quá hẹp, không dùng lại được
Lệnh có `|`, `;`, `&&`, `2>&1`, `$(...)` thì đề xuất khớp nguyên văn (#57, #61, #62). Lần sau agent đổi một ký tự là phải xin lại. Claude Code tự tách lệnh ghép và kiểm tra từng lệnh con, nên:
- Tách lệnh ghép thành các đoạn (bỏ qua dấu nằm trong nháy), đề xuất **một quy tắc cho mỗi đoạn** (`Bash(cargo test:*)`, `Bash(grep:*)`, `Bash(head:*)`). Thẻ hiện danh sách quy tắc và có ô chọn từng cái.
- Bỏ đoạn đã được cho phép sẵn (đã có trong quy tắc Always của dự án).
- Chuyển hướng (`2>&1`, `> file`) không thành quy tắc riêng. Ghi ra file vẫn phải qua quyền Edit/Write.
- `for`/`while`/`$(...)` không tách an toàn được thì giữ khớp nguyên văn như hiện nay, và chỉ cho Allow once.

### P4. Dấu `<`/`>` trong chuỗi giữ chỗ bị coi là lệnh ghép
`git commit -m "<message>"` (#68) bị khớp nguyên văn vì `is_compound` thấy `<`, `>`. Quy tắc tạo ra (#73) không khớp lệnh commit thật nào. Sửa: `is_compound` và cách tách từ phải bỏ qua ký tự nằm trong nháy đơn hoặc nháy kép.

### P5. Allow once có vẻ không có hiệu lực ở lượt chạy lại (#77, cần điều tra)
`Bash(git add:*)` đã được duyệt (#72), nhưng ở lượt sau `git add` vẫn bị chặn. Giả thuyết, Coder kiểm từng cái:
1. Lượt chạy lại đã bắt đầu trước khi người dùng bấm duyệt, nên `turn_rules` lấy lúc spawn chưa có quy tắc. Sau đó `mark_once_used` không đánh dấu nó, nhưng lượt kế tiếp lại do một yêu cầu khác đánh thức.
2. Có nhiều yêu cầu trùng nhau (#66, #70, #71 cùng `git switch -c feat/permissions`): mỗi lần duyệt đánh thức một lượt, quy tắc once bị tiêu ở lượt không chạy lệnh đó.
3. Agent chạy `git add` qua PowerShell chứ không qua Bash. Quy tắc `Bash(...)` không áp cho công cụ PowerShell (khớp với #83: "PowerShell chạy git được, Bash thì không").
Sửa đề xuất:
- Gộp các yêu cầu đang chờ theo `(member, rule)`.
- Quy tắc once chỉ bị tiêu khi lượt có dùng tới nó. Không biết chắc thì để dùng được cho tới hết lượt đầu tiên **bắt đầu sau** lúc duyệt.
- Duyệt nhiều thẻ của cùng một agent trong vài giây thì chỉ đánh thức một lần (gom như thư ký, khoảng 5 s).
- Ghi các quy tắc truyền cho `--allowedTools` vào log của lượt để soát lại.

### P6. Nhỏ
- Dòng sự kiện "Đã cấp quyền ..." cắt lệnh còn 60 ký tự ở tin xin quyền, nhưng tin cấp quyền lại in nguyên quy tắc dài (#57). Nên cắt như nhau.
- Thẻ nên báo khi quy tắc đề xuất trùng với quy tắc Always đã có (dấu hiệu quy tắc không có hiệu lực, như P5).

Thứ tự làm: P1 và P2 sửa ngay trên PR #3 (lỗ hổng an toàn), sau đó P4, P3, P5. P6 để sau.
