#!/usr/bin/env bash
# Dọn artifact build của Strix (Rust + frontend) để giải phóng ổ đĩa. Bản macOS/Linux của clean.ps1.
#
# Các mức dọn (--mode), mức sau gồm cả mức trước:
#   light (mặc định): xoá các thư mục lạ trong target/ (target riêng của các phiên review,
#                     flycheck...), giữ debug/, release/, tmp/ và thư mục target triple
#                     (aarch64-apple-darwin/...); xoá dist/; nếu đã cài cargo-sweep
#                     thì xoá artifact không dùng quá --days ngày. Lần build sau vẫn tăng dần.
#   hub:              light + `cargo clean -p strix-hub`. Dùng khi Cargo chạy test bằng binary
#                     cũ (sửa code mà số test không đổi).
#   debug:            light + xoá target/debug (giữ target/release). Lần build dev sau biên
#                     dịch lại toàn bộ.
#   full:             `cargo clean` (xoá cả target/), dist/, src-tauri/target/.
# --node-modules xoá thêm node_modules/ (cần `npm install` lại).
#
# Ví dụ:
#   ./scripts/clean.sh                      # dọn nhẹ
#   ./scripts/clean.sh --mode hub           # chữa test chạy binary cũ
#   ./scripts/clean.sh --mode full -n       # xem sẽ xoá gì, không xoá thật

set -euo pipefail

usage() {
    cat <<'EOF'
Dọn artifact build của Strix.

Cách dùng:  ./scripts/clean.sh [--mode <mức>] [--days <n>] [--node-modules] [--force] [--dry-run]

Mức (--mode, -m), mức sau gồm cả mức trước:
  light   (mặc định) xoá thư mục lạ trong target/ (giữ debug/, release/, tmp/ và thư mục
          target triple như aarch64-apple-darwin/), xoá dist/,
          chạy cargo-sweep nếu đã cài. Build sau vẫn tăng dần.
  hub     light + cargo clean -p strix-hub. Dùng khi test chạy binary cũ
          (sửa code mà số test không đổi).
  debug   light + xoá target/debug (giữ target/release). Build dev sau biên dịch lại toàn bộ.
  full    cargo clean + dist/ + src-tauri/target/.

Tuỳ chọn:
  -d, --days <n>      cargo-sweep xoá artifact không dùng quá n ngày (1-365, mặc định 14)
  --node-modules      xoá thêm node_modules/ (cần npm install lại)
  -f, --force         bỏ qua kiểm tra tiến trình đang chạy từ target/
  -n, --dry-run       chỉ liệt kê sẽ xoá gì, không xoá thật
  -h, --help          in hướng dẫn này

Ví dụ:
  ./scripts/clean.sh
  ./scripts/clean.sh --mode hub
  ./scripts/clean.sh --mode full --dry-run
EOF
}

die() { echo "Lỗi: $*" >&2; exit 1; }

mode="light"
days=14
node_modules=0
force=0
dry_run=0

while [ $# -gt 0 ]; do
    case "$1" in
        -m|--mode)
            [ $# -ge 2 ] || die "thiếu giá trị cho $1"
            mode=$(printf '%s' "$2" | tr '[:upper:]' '[:lower:]'); shift 2 ;;
        --mode=*)
            mode=$(printf '%s' "${1#*=}" | tr '[:upper:]' '[:lower:]'); shift ;;
        -d|--days)
            [ $# -ge 2 ] || die "thiếu giá trị cho $1"
            days="$2"; shift 2 ;;
        --days=*) days="${1#*=}"; shift ;;
        --node-modules) node_modules=1; shift ;;
        -f|--force) force=1; shift ;;
        -n|--dry-run|--whatif) dry_run=1; shift ;;
        -h|--help) usage; exit 0 ;;
        *) usage >&2; die "tham số không hợp lệ: $1" ;;
    esac
done

case "$mode" in
    light|hub|debug|full) ;;
    *) die "--mode phải là light, hub, debug hoặc full (nhận: $mode)" ;;
esac
case "$days" in
    ''|*[!0-9]*) die "--days phải là số nguyên 1-365 (nhận: $days)" ;;
esac
if [ "$days" -lt 1 ] || [ "$days" -gt 365 ]; then
    die "--days phải trong khoảng 1-365 (nhận: $days)"
fi

# Gốc repo = thư mục cha của scripts/. Kiểm tra đúng workspace Strix trước khi xoá gì.
root=$(cd "$(dirname "$0")/.." && pwd -P)
cargo_toml="$root/Cargo.toml"
if [ ! -f "$cargo_toml" ] || ! grep -q '^\[workspace\]' "$cargo_toml"; then
    die "không thấy Cargo workspace ở $root; dừng để tránh xoá nhầm."
fi
target="$root/target"

# Kích thước thư mục, tính bằng KB.
dir_size_kb() {
    if [ -d "$1" ]; then
        du -sk "$1" 2>/dev/null | awk '{print $1}'
    else
        echo 0
    fi
}

format_size() {
    awk -v kb="$1" 'BEGIN {
        if (kb < 0) { sign = "-"; kb = -kb } else { sign = "" }
        if (kb >= 1048576)   printf "%s%.1f GB", sign, kb / 1048576
        else if (kb >= 1024) printf "%s%.0f MB", sign, kb / 1024
        else                 printf "%s%d KB", sign, kb
    }'
}

remove_dir() {
    local path="$1" full
    [ -e "$path" ] || return 0
    # Chỉ xoá bên trong repo.
    full=$(cd "$path" && pwd -P) || die "không phân giải được đường dẫn: $path"
    case "$full" in
        "$root") die "từ chối xoá gốc repo: $full" ;;
        "$root"/*) ;;
        *) die "từ chối xoá ngoài repo: $full" ;;
    esac
    if [ "$dry_run" -eq 1 ]; then
        echo "  [dry-run] sẽ xoá $full"
    else
        echo "  xoá $full"
        rm -rf -- "$full"
    fi
}

run_cargo() {
    local line="cargo $*"
    if [ "$dry_run" -eq 1 ]; then
        echo "  [dry-run] sẽ chạy $line"
        return 0
    fi
    echo "  $line"
    # Chạy ở gốc repo (cargo-sweep không nhận --manifest-path).
    (cd "$root" && cargo "$@") || die "$line thất bại (mã $?)."
}

# File thực thi trong target/ đang chạy (Hub, app Tauri, test) có thể vẫn giữ file mở;
# xoá giữa chừng làm chúng hỏng. Trên macOS, cột comm của ps là đường dẫn đầy đủ.
if [ "$force" -eq 0 ] && [ -d "$target" ]; then
    running=$(ps -axww -o pid=,comm= | awk -v t="$target/" '
        { pid = $1; sub(/^[ \t]*[0-9]+[ \t]+/, ""); if (index($0, t) == 1) {
            n = split($0, parts, "/"); printf "%s%s (PID %s)", sep, parts[n], pid; sep = ", " } }')
    if [ -n "$running" ]; then
        die "đang có tiến trình chạy từ target/: $running. Tắt chúng trước, hoặc chạy lại với --force."
    fi
fi

echo "Strix clean: mức $mode"
before=$(dir_size_kb "$target")
echo "target/ trước khi dọn: $(format_size "$before")"

if [ "$mode" = "full" ]; then
    run_cargo clean
    remove_dir "$root/src-tauri/target"
else
    # Thư mục lạ trong target/: mọi thứ trừ debug/, release/, tmp/ (CARGO_TARGET_TMPDIR của test),
    # thư mục target triple (vd. aarch64-apple-darwin/ của `tauri build --target ...`)
    # và file đánh dấu của Cargo.
    triples=$(rustc --print target-list 2>/dev/null || true)
    if [ -d "$target" ]; then
        for dir in "$target"/* "$target"/.[!.]*; do
            [ -d "$dir" ] && [ ! -L "$dir" ] || continue
            name=$(basename "$dir")
            case "$name" in
                debug|release|tmp) continue ;;
            esac
            if [ -n "$triples" ] && printf '%s\n' "$triples" | grep -qxF "$name"; then
                continue
            fi
            remove_dir "$dir"
        done
    fi

    if command -v cargo-sweep >/dev/null 2>&1; then
        run_cargo sweep --time "$days"
    else
        echo "  (bỏ qua cargo-sweep: chưa cài. Cài bằng: cargo install cargo-sweep)"
    fi

    [ "$mode" = "hub" ] && run_cargo clean -p strix-hub
    [ "$mode" = "debug" ] && remove_dir "$target/debug"
fi

remove_dir "$root/dist"
[ "$node_modules" -eq 1 ] && remove_dir "$root/node_modules"

if [ "$dry_run" -eq 0 ]; then
    after=$(dir_size_kb "$target")
    echo "target/ sau khi dọn: $(format_size "$after") (giải phóng $(format_size $((before - after))))"
fi
