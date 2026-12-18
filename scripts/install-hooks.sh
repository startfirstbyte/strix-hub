#!/usr/bin/env bash
# Points this clone's Git hooks at .githooks/, so every agent and person runs the same gates.
set -euo pipefail
cd "$(git rev-parse --show-toplevel)"
chmod +x .githooks/* scripts/check.sh
git config core.hooksPath .githooks
echo "Git hooks installed: pre-commit (rules-check, fmt, eslint) and pre-push (scripts/check.sh --changed)."
