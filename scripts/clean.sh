#!/usr/bin/env bash
# Clean the artifact build of Strix (Rust + frontend) to release the drive.
#
# The clearance levels (--mode), the following levels include the
#   previous level: light (default): delete foreign folders in the
#                     target/ (specific target of review sessions, flycheck...), keep debug/, release/,
#                     tmp/ and target triple folders (aarch64-apple-darwin/...); delete dist/; if
#                     load-sweep is installed delete artifact not used --days day.
#   hub: light + `cargo clean -p strix-hub` . Used when Cargo runs the test
#                     using the old binary (correct code with the test number unchanged).
#   debug: light + delete
#                     target/debug (keep target/release).
#   `cargo clean` (including target/), dist/, src-tauri/target/.
# --node-modules delete the node_modules/ (needs `npm install` again).
#
# For example: ./scripts/clean.sh # lightly clear ./scripts/clean.sh --mode
#   hub # fix the test running the
#   old binary ./scripts/clean.sh --mode full -n #
#   see what will be deleted, not actually deleted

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

# Quick repo = parent directory of scripts. Check the correct Strix workspace before deleting anything.
root=$(cd "$(dirname "$0")/.." && pwd -P)
cargo_toml="$root/Cargo.toml"
if [ ! -f "$cargo_toml" ] || ! grep -q '^\[workspace\]' "$cargo_toml"; then
    die "không thấy Cargo workspace ở $root; dừng để tránh xoá nhầm."
fi
target="$root/target"

# Folder size, calculated in KB.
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
    # Just erase the inside of the repository.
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
    # Run at the repo root (cargo-sweep not receiving --manifest-path).
    (cd "$root" && cargo "$@") || die "$line thất bại (mã $?)."
}

# The executable files in the target/running (Hub, Tauri app, test) can still keep the files open; delete
# the middle until they become corrupted. On macOS, the comm column of ps is the full path.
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
    # Foreign directories in the target/: everything except debug/, release/, tmp/
    # (CARGO_TARGET_TMPDIR of the test), the target triple directory (vd.
    # aarch64-apple-darwin/ of the `tauri build --target ...` ) and the Cargo markup file.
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
