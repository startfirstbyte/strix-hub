#!/usr/bin/env bash
# Runs the same gates as CI (.github/workflows/ci.yml) plus scripts/rules-check.mjs, so an agent of
# any provider can verify its change locally before it reports the work as done.
#
# Usage: ./scripts/check.sh [--changed] [--no-test] [--base <ref>]
#   --changed   run only the Rust or frontend gates whose files changed since the base
#   --no-test   skip `cargo test` and `npm test` (fast pre-commit style run)
#   --base      ref to diff against (default: merge base with origin/main)

set -euo pipefail
cd "$(git rev-parse --show-toplevel)"

changed=false
run_tests=true
base=""
while [[ $# -gt 0 ]]; do
    case "$1" in
        --changed) changed=true ;;
        --no-test) run_tests=false ;;
        --base) base="$2"; shift ;;
        -h|--help) sed -n '2,9p' "$0"; exit 0 ;;
        *) echo "check.sh: unknown option $1" >&2; exit 2 ;;
    esac
    shift
done

if [[ -z "$base" ]]; then
    base="$(git merge-base HEAD origin/main 2>/dev/null || git merge-base HEAD main 2>/dev/null || echo HEAD)"
fi

rust=true
frontend=true
if $changed; then
    files="$(git diff --name-only "$base"; git ls-files --others --exclude-standard)"
    # src/canvas-probe/ is compiled into the desktop app with include_str!.
    grep -qE '\.rs$|Cargo\.(toml|lock)$|^db/|clippy\.toml$|^src/canvas-probe/' <<<"$files" || rust=false
    grep -qE '^src/|^scripts/.*\.mjs$|package(-lock)?\.json$|tsconfig|eslint|vite' <<<"$files" || frontend=false
fi

failed=()
step() {
    local name="$1"; shift
    printf '\n▶ %s\n' "$name"
    if "$@"; then printf '✔ %s\n' "$name"; else printf '✘ %s\n' "$name"; failed+=("$name"); fi
}

step "rules-check" node scripts/rules-check.mjs --base "$base"

if $rust; then
    step "cargo fmt" cargo fmt --all --check
    # tauri::generate_context! needs the frontend directory at compile time.
    mkdir -p dist
    step "cargo clippy" cargo clippy --workspace --all-targets --locked -- -D warnings
    $run_tests && step "cargo test" cargo test --workspace --locked
fi

if $frontend; then
    step "eslint" npm run --silent lint
    step "typecheck" npm run --silent typecheck
    $run_tests && step "npm test" npm test --silent
fi

echo
if [[ ${#failed[@]} -gt 0 ]]; then
    echo "check.sh: FAILED → ${failed[*]}"
    echo "Fix the failures above and run it again. Do not bypass the hooks with --no-verify."
    exit 1
fi
echo "check.sh: all gates passed (rust=$rust frontend=$frontend tests=$run_tests)"
