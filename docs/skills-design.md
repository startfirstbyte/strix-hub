# Quản lý Skill trong Strix (đặc tả thiết kế + logic triển khai)

Mục tiêu: người dùng thêm/bật/tắt skill một lần trong Strix, dùng được cho cả **Claude Code** và **Antigravity (agy)**.

## 1. Sự thật về hai provider (đã kiểm tra trên máy)

| | Claude Code | Antigravity |
|---|---|---|
| Thư mục skill (user) | `~/.claude/skills/<tên>/SKILL.md` | `~/.gemini/config/skills/<tên>/SKILL.md` |
| Định dạng | thư mục + `SKILL.md` (frontmatter `name`, `description`) + `references/` tuỳ chọn | giống hệt |
| Skill dựng sẵn | plugin | `~/.gemini/antigravity-cli/builtin/skills` (chỉ đọc, không đụng) |

Vì cùng định dạng nên **một nguồn, cài ra hai nơi**, không cần chuyển đổi nội dung.

## 2. Mô hình

- **Thư viện Strix**: `<STRIX_HOME>/skills/<tên>/SKILL.md` là nguồn duy nhất của skill do Strix quản lý.
- **Cài đặt (install)**: bật skill cho provider X = đặt bản sao vào thư mục skill của X. Mỗi provider bật/tắt độc lập (2 công tắc trên mỗi dòng).
- **Cách đặt**: copy thư mục (không symlink, vì Windows cần quyền admin). Ghi `.strix-managed.json` trong thư mục đích: `{source, hash, installed_at}` để biết skill nào do Strix cài, phát hiện bị sửa tay (hash lệch → trạng thái "Đã sửa ngoài"), và gỡ an toàn.
- **Không bao giờ ghi đè/xoá** thư mục skill không có `.strix-managed.json`. Khi trùng tên, người dùng có thể cài bản Strix dưới tên mới hoặc bỏ qua. Chỉ cho phép thay thế bản đã được Strix quản lý và bị sửa ngoài sau khi người dùng xác nhận.
- **Skill có sẵn trên máy** (đã nằm trong `~/.claude/skills` hoặc `~/.gemini/config/skills` mà Strix không quản lý): hiện ở mục "Trên máy", chỉ có nút **Nhập vào Strix** (copy về thư viện, không đổi bản gốc).

## 3. Nguồn thêm skill

1. **Từ thư mục** (chọn thư mục chứa SKILL.md).
2. **Từ file .zip / .skill**.
3. **Từ GitHub URL** (repo hoặc đường dẫn con), dùng `STRIX_GIT` (clone nông vào thư mục tạm).
4. **Tạo mới** (form: tên, mô tả, nội dung → sinh SKILL.md).

Mọi nguồn đi qua một bước **kiểm tra (validate)** trước khi vào thư viện:
- có `SKILL.md`, frontmatter có `name` (kebab-case, ≤64) và `description` (≤1024, không rỗng);
- chống path traversal / symlink thoát khỏi thư mục (zip-slip); giới hạn kích thước (ví dụ 5 MB, 500 file);
- quét sơ bộ: liệt kê file thực thi (`.sh`, `.ps1`, `.py`) để người dùng thấy trước khi bật. Nội dung skill là **dữ liệu không tin cậy** → màn xem trước phải hiện cảnh báo khi có script.

## 4. API (thêm vào `/api`, `crates/hub/src/api.rs`, logic ở `skills.rs`)

```
GET    /api/skills                     -> [{name, description, source, hash, has_scripts, installs:{claude:state, agy:state}}]
GET    /api/skills/local               -> skill có sẵn trên máy chưa do Strix quản lý (cho "Nhập vào Strix")
POST   /api/skills                     {kind: "dir"|"zip"|"git"|"new", ...}  -> thêm vào thư viện (validate)
POST   /api/skills/preview             {kind, ...} -> nội dung đã parse + cảnh báo, chưa ghi gì
PUT    /api/skills/{name}/install      {provider: "claude"|"agy", on: bool, force?: bool}
DELETE /api/skills/{name}              -> gỡ khỏi cả 2 provider (chỉ bản có manifest) rồi xoá khỏi thư viện
POST   /api/skills/{name}/update       -> cài lại bản thư viện vào các provider đang bật
```

`state` của mỗi provider: `off | on | outdated | modified | conflict | provider_missing`.
`force` xác nhận thay thế bản đã được Strix quản lý và bị sửa ngoài. Nếu thư mục đích thiếu manifest, API vẫn trả `conflict`.
Tauri: thêm lệnh chọn thư mục/zip qua dialog; webview vẫn chỉ gọi `api(...)` (xem `src/lib/api.ts`).

## 5. Logic triển khai

- Module mới `crates/hub/src/skills.rs`: `list`, `validate`, `add`, `install(provider,on)`, `remove`, `scan_local`. Đường dẫn gốc provider tính từ `dirs::home_dir()` giống `ensure_agy_config`, ghi đè được bằng env `STRIX_CLAUDE_SKILLS_DIR`, `STRIX_AGY_SKILLS_DIR` (để test dùng thư mục tạm).
- Ghi nguyên tử: copy vào `<đích>.tmp-<rand>` rồi `rename`; lỗi giữa chừng thì dọn tmp.
- Không cần DB cho nội dung (thư mục là nguồn thật). Có thể thêm bảng `skills(name, source, added_at)` nếu cần lịch sử; nếu thêm thì theo quy trình schema (schema.sql + migration + `SCHEMA_VERSION`).
- Provider chưa cài CLI (`find_cli` không thấy): vẫn cho cài, nhưng hiện trạng thái `provider_missing` (nhẹ nhàng, không chặn).
- Hiệu lực: skill mới được agent nạp ở **lượt kế tiếp** (Strix chạy mỗi turn một process nên không cần restart). Phiên đang mở tay ngoài Strix có thể cần mở lại; UI ghi chú điều này.
- Skill theo phòng/theo vai (giai đoạn 2): vai có trường `skills[]`, và Hub nhắc tên skill trong context pack khi join/wake. Không làm trong bản đầu.
- Bảo mật: tên skill chỉ `[a-z0-9-]`, kiểm tra đường dẫn đích nằm trong thư mục skill của provider; từ chối symlink khi nhập; GitHub URL chỉ `https://`.
- Test (`crates/hub/tests/skills.rs`): validate đúng/sai, zip-slip bị chặn, cài/gỡ hai provider với thư mục tạm, không đụng thư mục không có manifest, phát hiện `modified`/`outdated`, xung đột tên.

## 6. Màn hình cần thiết kế (Desktop app, UI tiếng Anh, theo style Morning/Night Mist hiện có)

Vị trí: mục **Skills** trong navigator, cạnh Roles/Connections.

1. **Skills (danh sách)**: ô tìm kiếm, tab `Library | On this machine`, mỗi dòng: tên, mô tả 1–2 dòng, chip nguồn (folder/zip/GitHub/created), badge `scripts`, **2 công tắc `Claude` / `Antigravity`** kèm trạng thái (outdated/modified/conflict/CLI not found), menu `…` (View, Update, Remove). Nút chính **Add skill**. Trạng thái rỗng có hướng dẫn.
2. **Add skill (dialog/drawer 3 bước)**: chọn nguồn (4 thẻ) → **Preview** (frontmatter đã parse, cây file, cảnh báo script/kích thước, kết quả validate) → chọn provider cần bật (mặc định cả hai) → Add.
3. **Chi tiết skill (inspector bên phải)**: SKILL.md render, cây file, đường dẫn đã cài của từng provider, lịch sử trạng thái, nút Update/Remove.
4. **Xung đột / đã sửa ngoài**: hộp thoại có diff ngắn và hai lựa chọn Keep both (đổi tên) / Skip. Hiện thêm Replace khi bản đã được Strix quản lý bị sửa ngoài.
5. **Khung hẹp 420px** cho danh sách (khi canvas mở song song) và Dark/Light.
6. **Artboard "Logic"**: sơ đồ luồng `Nguồn → Validate → Thư viện Strix → (copy) → ~/.claude/skills + ~/.gemini/config/skills`, bảng `state`, bảng API ở mục 4. Đây là phần "logic implement" nằm ngay trong thiết kế.

## 7. Giai đoạn

1. `skills.rs` + API + test, UI danh sách + Add (thư mục/zip/tạo mới).
2. Nguồn GitHub, Nhập skill có sẵn, update/outdated.
3. Gán skill theo vai/phòng.
