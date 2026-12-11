# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

## What this is

Strix is a local "meeting room" for AI agent sessions (Claude Code, Antigravity and Codex). A Rust Hub serves an MCP server; agents are launched by Strix itself (no self-opened sessions or invite links); the user (the "boss") creates rooms, assigns roles, and approves work through a CLI (`strix`) or a Tauri desktop app. Spec and UI design live in claude.ai artifacts linked from `README.md`; `docs/decisions.md` is the newer source of truth when they disagree and tracks which decisions are implemented.

## Commands

```
cargo build --release                 # builds target/release/strix(.exe)
cargo test                            # all Rust tests (workspace: crates/hub + src-tauri)
cargo test -p strix-hub --test e2e    # one integration test file (e2e | agents | watch | memguard | proctree | reply)
cargo test -p strix-hub <name>        # single test by name filter
./target/release/strix serve          # run the Hub on 127.0.0.1:7777

npm install
npm run tauri dev                     # desktop app with hot reload (Vite on :1420)
npm run tauri build                   # NSIS + MSI installers
npm run build                         # frontend only: tsc --noEmit + vite build (the type check)
```

`crates/hub/tests/agents.rs` is `#![cfg(unix)]` (it uses fake `claude`/`agy` shell scripts), so it is silently skipped on Windows.

Env vars: `STRIX_HOME` (data dir, default `%LOCALAPPDATA%\Strix`, holds `strix.db` and `token`), `STRIX_PORT` (7777), `STRIX_MEM_LIMIT_MB` (Windows only: memory cap per process in agent turns, default 8192, `off`/`0` removes the cap), `STRIX_MEM_MIN_FREE_PCT` (Windows only: no new agent turns while free physical memory is below this percentage, default 15, resumes at 5 points above it, `off`/`0` disables, max 90), and command overrides `STRIX_CLAUDE_CMD` (claude; the old name `STRIX_SECRETARY_CMD` still works), `STRIX_AGY_CMD`, `STRIX_GIT`, `STRIX_GH`.

## Architecture

Cargo workspace with two crates plus a React frontend:

- **`crates/hub`** (package `strix-hub`, lib name `strix`, bin `strix`). `lib.rs::serve` opens SQLite, then `start_background` spawns the long-running loops, and `transport::app` builds the axum router:
  - `/mcp` — rmcp Streamable HTTP server (`transport/mcp.rs`, thin tool wrappers over `Hub`).
  - `/api` — management API for the user (`transport/api.rs`), used by both the CLI (`main.rs`) and the desktop app.
  - `transport/auth.rs` requires the bearer token on `/mcp` and `/api` and **rejects any request carrying an `Origin` header** (blocks browsers).
- **`hub.rs`** is the core: `Hub` owns a single `Mutex<rusqlite::Connection>` (only the Hub writes the DB), per-member wakers (`Notify`; nothing awaits them since `hub_wait` was removed, `agent_loop` polls the inbox), message routing (legacy `flow = 'roles'` wakes `@role`-mentioned / replied-to / handed-off members, or the Master identified by `roles.template_id = 'master'` on untargeted user messages; `flow = 'labels'` routes untargeted user messages to `rooms.master_member_id`, auto-renames `"New room"` from the first user message, provides `room_defaults`, and tags messages with `messages.task_id`), auto-posting a launched agent's final answer (`post_turn_reply`, with its own routing), and the context pack sent on join/wake (room info, role or label instructions, new messages within a token budget).
- **`tasks/`** implements plans and dependency-ordered tasks for `flow = 'labels'` rooms: Master creates plans (`plans`, `tasks`, `task_deps`) via `hub_tasks`, workers update progress via `hub_task_update`, the Hub dispatches unblocked tasks to matching labeled providers, finalizes task state at turn end, and notifies Master once via `plans.reported_at`.
- **`permissions/`** enforces approval cards, project/role rules, and `write_policy` (one `writer_member_id` in `roles` rooms vs. the `Code` label `writes_code = 1` in `labels` rooms). `permissions/prompt_waits.rs` owns in-turn `hub_permission` waiters: they register before the connection lock is released, are claimed only after the decision commits, and only the last waiter to time out closes a rule-less card. Lock order is `conn` → `prompt_waits`.
- **Background loops** (all take a `CancellationToken`):
  - `storage/maintenance.rs` — `cleanup_loop` removes old approval and inbox records. `agents/runner.rs` finds `claude` and writes the base `claude-mcp.json` in the data directory.
  - `agents/mod.rs` — `agent_loop` for agents Strix launches itself: one process per turn (no resident process), started when the agent has a waking inbox message; Claude resumes via `--session-id`/`--resume`, Antigravity via `agy -p ... --conversation`. Limits: `MAX_PARALLEL` 3 turns, 60 min per turn by default (set `STRIX_TURN_TIMEOUT_MINS` to override) with the timer paused while the turn is waiting on a `hub_permission` approval, exponential backoff on failed turns, and serialization of concurrent `Code`-labeled turns within the same `labels` room. Before `ActivityGuard` clears in-memory turn activity at turn end, `SaveTaskActivityGuard` in `run_spawned` persists `run_seconds`, `tool_count`, `steps_json`, and `tools_json` into `tasks`. A successful turn's final answer (Claude `result`, agy `response`) is posted to the room as the agent's message, so the turn prompt tells agents not to repeat it with `hub_post`. It also patches `~/.gemini/...` config to register Strix for `agy`. The Claude, Antigravity and Codex adapters in `agents/providers/` build CLI commands and parse their output. `agents/mod.rs` keeps the dispatchers and the shared runner. Each Claude turn gets its own MCP config file (`agent-mcp-<member_id>-<nonce>.json`, created only after the command is built) owned by the `TempMcpConfig` guard, which deletes it on every exit path.
  - `agents/proctree.rs` — every agent turn is spawned through it. On Windows each turn gets its own Job Object (kill-on-close plus the per-process memory cap), so ending the turn or the Hub kills the whole process tree, including anything the agent left running.
  - `agents/memguard.rs` — low-memory guard for `agent_loop` (pause/resume with hysteresis, one room event per affected room). `Hub::new` leaves it off; `serve` turns it on, and tests inject a fake memory reader with `Hub::guard_memory`.
  - `agents/login.rs` — sign-in to `claude`/`agy` through `portable-pty` (ConPTY on Windows); used by the Tauri commands `start_login`/`send_login_input`/`cancel_login`, not by `/api`.
  - `projects/watch.rs` — every 10 s for active rooms: git branches (`projects/git.rs`), PRs via `gh`, canvas file mtimes; PR state changes become room events.
- **Agent identity is `member_key`**, created by the Hub when it launches an agent and passed in each turn prompt (agents never call `hub_join`; the tool no longer exists), then passed to every MCP tool; an unknown key errors — not the MCP session (the MCP 2026-07-28 spec has no sessions).
- **Database**: `db/schema.sql` is embedded via `include_str!` for fresh DBs; `storage/db.rs::prepare` upgrades older DBs with `db/migrations/NNN_*.sql` keyed on `PRAGMA user_version` (currently `SCHEMA_VERSION = 19`). A schema change means: edit `schema.sql`, add a migration file, bump `SCHEMA_VERSION`, and extend the upgrade chain in `prepare`. Default roles and labels are seeded in `storage/db.rs`. `pending_results` (tasks marked done mid-turn, whose dependents wait for the turn to end) is a TEMP table created in `prepare`; it is not in `schema.sql` and needs no migration.
- **`src-tauri`** (crate `strix-app`): runs the Hub in-process (or reuses one already listening on the port, sharing the data dir/token). Because the Hub rejects `Origin`, the webview never calls HTTP directly: the Tauri command `api(method, path, body)` proxies to `/api` with the token. Canvas artboards (agent-written HTML in the project's `.strix/canvas/<page>/`, with a fallback to a legacy root `canvas/`) are served through the custom `strixcanvas://` protocol with a sandbox CSP and shown in `sandbox="allow-scripts"` iframes.
- **`src/`** (React 19 + TS + Vite): all Hub access goes through `src/lib/api.ts` (`invoke("api", ...)`); the only Tauri event is `login-event` (PTY sign-in on the Connections screen, emitted from `strix::login`); otherwise components refresh with `usePoll` (`src/stores/poll.ts`, every 2–8 s). Layout: `components/navigator` (left), `workspace` (room, chat, canvas, roles, lobby, `LabelPicker`, `TaskBlock`), `inspector` (members, add agent, `ProvidersDialog`, file viewer).

## Conventions

- Code comments, doc comments, CLI output, and Hub messages to agents are in **Vietnamese**; the desktop UI text is **English** (see `docs/decisions.md`). Match the existing language of whatever you edit.
- When a decision changes or ships, update its row/"Bản" column in `docs/decisions.md`.
