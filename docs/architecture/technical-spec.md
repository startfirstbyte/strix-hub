---
type: Reference
title: Strix Technical Specification
description: Rust architecture, SQLite, HTTP API, MCP, and the agent lifecycle on main.
tags: [architecture, rust, sqlite, mcp, tauri]
status: stable
generated: { by: codex/gpt-6, at: "2026-12-11T13:54:16Z" }
sources:
  - id: rust-library
    resource: https://github.com/startfirstbyte/strix/tree/f3514434a4e3b33948cba77c4f7e7dc87cdb9666/crates/hub/src
    title: Hub library exports and implementation modules
  - id: workspace
    resource: https://github.com/startfirstbyte/strix/blob/7d19a70e30e86b4b1dfd0cf73e10d451fbf92dc0/Cargo.toml
    title: Cargo workspace
  - id: hub-entry
    resource: https://github.com/startfirstbyte/strix/blob/7d19a70e30e86b4b1dfd0cf73e10d451fbf92dc0/crates/hub/src/lib.rs
    title: Hub startup and background loops
  - id: tauri-bridge
    resource: https://github.com/startfirstbyte/strix/blob/7d19a70e30e86b4b1dfd0cf73e10d451fbf92dc0/src-tauri/src/lib.rs
    title: Tauri to HTTP API bridge
  - id: storage
    resource: https://github.com/startfirstbyte/strix/blob/7d19a70e30e86b4b1dfd0cf73e10d451fbf92dc0/crates/hub/src/storage/db.rs
    title: SQLite schema and migration sequence
  - id: mcp
    resource: https://github.com/startfirstbyte/strix/blob/7d19a70e30e86b4b1dfd0cf73e10d451fbf92dc0/crates/hub/src/transport/mcp.rs
    title: Hub MCP tools
  - id: http-api
    resource: https://github.com/startfirstbyte/strix/tree/c64ed6eb0188e1b68f79093aa42f44255f29a68d/crates/hub/src/transport/api
    title: HTTP API routes and resource handlers
  - id: task-modules
    resource: https://github.com/startfirstbyte/strix/tree/025b5da6feb4d9d38ff63d759f5ac5d246e0fa08/crates/hub/src/tasks
    title: Hub task planning, dispatch, and settlement modules
  - id: hub-modules
    resource: https://github.com/startfirstbyte/strix/tree/125f68e4717112136debb6f2f8b6a6fdf59110d9/crates/hub/src/hub
    title: Hub modules
  - id: permission-modules
    resource: https://github.com/startfirstbyte/strix/tree/de90762a01c5bed116dd510158c8fb24af9402fa/crates/hub/src/permissions
    title: Hub permission modules
  - id: providers
    resource: https://github.com/startfirstbyte/strix/tree/4bd679fc7d73d1505c1a018e30b255dc9eee8e9c/crates/hub/src/agents/providers
    title: Provider CLI adapters
---

# Strix Technical Specification

This specification describes the current source. The pinned sources in the metadata record the revisions it was first written from. Use the [domain map](../domain/index.md) for business rules and code entry points, or the [design decisions](../design/decisions.md) for change history.

<a name="1-tổng-quan"></a>
## 1. Overview

Strix is a local desktop application developed primarily for Windows. Users create rooms, assign work, and approve actions for agents running Claude Code, Antigravity, or Codex.

- The React UI invokes Tauri commands in `strix-app`. Tauri calls the Hub at `/api` over local HTTP even when both share a process, and reuses one `ureq::Agent` so that connections stay open between calls. The `strix` CLI also calls `/api` over local HTTP.[^tauri-bridge]
- The Hub starts one child process per agent turn. Claude Code, Antigravity, and Codex call the Hub at `/mcp` using MCP Streamable HTTP.
- Both endpoints use the same Hub and SQLite database.

The Hub listens on `127.0.0.1:7777` by default. Set `STRIX_PORT` to change the port.[^hub-entry] If `strix serve` is already running with the same port and data-directory token, the app uses that Hub.

### Local Logs

The [Hub CLI](../../crates/hub/src/main.rs) and [desktop app](../../src-tauri/src/lib.rs) call [init_logging](../../crates/hub/src/logging.rs) before starting the Hub. The startup event shows the URL, data directory and log folder. Set `STRIX_HOME` to override the platform's local data directory for Strix. Look in its `logs/` subdirectory for `hub.log.YYYY-MM-DD` or `app.log.YYYY-MM-DD`.

`RUST_LOG` controls both outputs and defaults to `info` when absent or invalid. Use `RUST_LOG=debug` for more detail. Stdout remains available if file setup fails. Only Strix targets go to disk, so HTTP library diagnostics stay out of the files. Keep tokens, commands and message bodies out of events and panic payloads.

At `info`, [`Permission denied`](../../crates/hub/src/permissions/denial.rs) records a fixed `tool` label (`unknown` for unrecognized names), `source` (`user`, `expired`, `write_policy`, `not_reviewable`, `turn_ended`, `unidentified`, `error` or `provider_exit`), known `member`, `room` and `task` IDs, and `request` only for an existing permission card. Commands, paths, notes and denial messages stay out of this event.

Turn logs use the executing task ID when one exists, then the task inherited from a wake-up or the open task at turn start. Task dispatch logs use the assigned task, and permission decisions use the task saved with the request. Events outside a task can omit that field. Each task status change logs `Task status changed` at `debug` with the task, actor, event and target status, and never the note.

At the default `info` level, look for `Agent turn started`, `Provider process spawned`, and `Agent turn finished` for the affected room, member, and task. The finish event gives the provider, outcome and elapsed time in milliseconds. A provider exit event records its PID and exit status when observed. If the process must be cleaned up before an exit is observed, the finish event shows `exit_observed=false` and leaves the exit code empty. These events record metadata only.

A running provider emits one `Provider turn has no output` warning after 300 seconds without bytes on stdout or stderr. Set a positive integer `STRIX_TURN_STALL_SECS` in the Hub or desktop process environment to change the threshold. Strix reads it on first use in each process and defaults to 300 if absent or invalid. Silence can also occur during normal work or while waiting for approval. The warning leaves the provider running. The separate `STRIX_TURN_TIMEOUT_MINS` budget still defaults to 60 minutes and pauses during in-turn approval. [Turn diagnostics](../../crates/hub/src/agents/diagnostics.rs).

Files rotate daily at UTC midnight on the next write. Each prefix keeps up to seven files with no byte limit. The background writer drains on guard drop. Abrupt termination or a full queue can lose events. The panic hook records the message, source location and a forced backtrace before calling the previous hook.

<a name="2-cấu-trúc-repo"></a>
## 2. Repository Map

The Cargo workspace contains [`strix-hub`](../../crates/hub/Cargo.toml) and [`strix-app`](../../src-tauri/Cargo.toml).[^workspace]

### Public Rust API

The [library root](../../crates/hub/src/lib.rs) exports the following entry points under `strix`. The table groups them by caller. The HTTP, MCP and CLI protocols have their own contracts.

| Caller | Library items |
|---|---|
| [Desktop](../../src-tauri/src/lib.rs) and [CLI](../../crates/hub/src/main.rs) | Both use `data_dir`, `port`, `logging::init_logging` and `auth::load_or_create_token`. The CLI uses `serve` and `text::same_name`. |
| Desktop | `serve_with_owner`, `auth::new_token`, `api::SANDBOX_CSP`, `files::sha256_bytes`, `agents::Provider::{parse, app}`, `login::{start_login, LoginEvent, LoginSession}` and session methods `send_input` and `cancel`. |
| [Integration tests](../../crates/hub/tests/) | `app`, `app_with_agent_token`, `db::{open, open_in_memory}`, `hub::Hub` and the methods below. Results include `RoomInfo`, `MemberView`, `MessageView`, `AgentJob`, `AttachmentView` and `PrView`. |
| Agent and login tests | `agents::{AgentEngine, Provider, agent_loop}`, `runner::write_mcp_config`, `memguard::{MemoryGuard, MemoryStatus}`, `login::{start_login_with, LoginOptions, LoginEvent, LoginSession}` and session methods `id`, `is_finished`, `send_input` and `cancel`. |
| Watcher and Windows tests | `git::{find_program, GitStatus, PrState}`, `watch::{check_room, ActiveRoom, Tools}` and `proctree::{spawn, wait, ProcessTree, Finished}`. |

Integration tests use these `Hub` methods.

- Rooms and messages use `new`, `set_owner_key`, `create_room`, `add_test_member`, `remove_member`, `members`, `post_user`, `post_agent`, `messages` and `read`.
- Agent tests use `launch_test_agent`, `agents_with_work`, `agent_job` and `guard_memory`.
- Files and project tests use `attach`, `attachments`, `attachment_content`, `canvas`, `canvas_file`, `canvas_comment`, `canvas_version`, `active_rooms`, `environment`, `save_git`, `link_pr`, `link_pr_user`, `room_prs` and `save_pr`.

### File and Provider Modules

Each root keeps its Rust module path. Its sibling directory contains `tests.rs` and the following implementation files.

| Root under `crates/hub/src` | Responsibility |
|---|---|
| `rooms/files.rs` | Attachment storage and Hub methods. [project_files.rs](../../crates/hub/src/rooms/files/project_files.rs) lists project files and registers links. [canvas.rs](../../crates/hub/src/rooms/files/canvas.rs) reads artboards, metadata and kit styles. |
| `storage/db.rs` | Connection setup and migration transactions. [seeds.rs](../../crates/hub/src/storage/db/seeds.rs) supplies the built-in labels and their instructions. |
| `agents/login.rs` | PTY session lifecycle and sign-in outcomes. [terminal.rs](../../crates/hub/src/agents/login/terminal.rs) decodes ANSI sequences and links across reads. |
| `agents/proctree.rs` | Process supervision and output capture. [win.rs](../../crates/hub/src/agents/proctree/win.rs) manages Windows Job Objects. [scope.rs](../../crates/hub/src/agents/proctree/scope.rs) limits memory on Linux. |
| `agents/powershell.rs` | Runs an approved PowerShell script on Windows for `hub_run_command`. |
| `agents/providers/codex.rs` | Codex command and review adapter. [discovery.rs](../../crates/hub/src/agents/providers/codex/discovery.rs) selects the installed CLI. |
| `agents/providers/claude.rs` | Claude command and output adapter. [transcript.rs](../../crates/hub/src/agents/providers/claude/transcript.rs) finds session transcripts and reads context usage. [model_usage.rs](../../crates/hub/src/agents/providers/claude/model_usage.rs) reads the tokens of each model in a run. |
| `agents/providers/review_rpc.rs` | Shared RPC and turn supervision. [live.rs](../../crates/hub/src/agents/providers/review_rpc/live.rs) holds the opt-in live review test. |

### Hub Domain Code and Agents

| Path | What to read next |
|---|---|
| [`crates/hub/src/hub.rs`](../../crates/hub/src/hub.rs) | `Hub` state, [rooms, members, messages, and inboxes](../domain/rooms-and-chat.md). See [Hub modules](#hub-modules) for the implementation. |
| [`crates/hub/src/rooms/`](../../crates/hub/src/rooms/) | `design_rules.rs` holds the shared design kit rule. `files.rs` handles [attachments and canvas](../domain/project-resources.md). |
| [`crates/hub/src/tasks/`](../../crates/hub/src/tasks/) | [Work Planning](../domain/work-planning.md). [status.rs](../../crates/hub/src/tasks/status.rs) owns every `tasks.status` write. See the [task module map](#task-modules).[^task-modules] |
| [`crates/hub/src/harness/`](../../crates/hub/src/harness/) | Validate and snapshot profiles, register gate implementations, and evaluate task completion through a read-only gate context. See [Harness profiles](../domain/work-planning.md#harness-profiles). |
| [`harness/profiles/software/`](../../crates/hub/src/harness/profiles/software/) | Build the default profile and define its gates, verification storage, reminders, reviews, and fix requests. The gates query the current task transaction through the harness's read-only context. |
| [`crates/hub/src/permissions/`](../../crates/hub/src/permissions/) | [Permissions and Approval](../domain/permissions.md). Start with [decision.rs](../../crates/hub/src/permissions/decision.rs) for approval decisions and [policy.rs](../../crates/hub/src/permissions/policy.rs) for write access.[^permission-modules] |
| [`crates/hub/src/mcp_servers/`](../../crates/hub/src/mcp_servers/) | [Local MCP storage](../domain/permissions.md#local-mcp-storage). [store.rs](../../crates/hub/src/mcp_servers/store.rs) owns server definitions and tool policies, [signature.rs](../../crates/hub/src/mcp_servers/signature.rs) signs and verifies them, and [secrets.rs](../../crates/hub/src/mcp_servers/secrets.rs) wraps the OS credential store. [client.rs](../../crates/hub/src/mcp_servers/client.rs) manages local stdio connections, and [gate.rs](../../crates/hub/src/mcp_servers/gate.rs) applies tool policies to agent calls. [proposals.rs](../../crates/hub/src/mcp_servers/proposals.rs) keeps the servers agents suggest. |
| [`crates/hub/src/agents/`](../../crates/hub/src/agents/) | [Agent Execution](../domain/agent-execution.md). [scheduler.rs](../../crates/hub/src/agents/scheduler.rs) schedules turns. [providers/mod.rs](../../crates/hub/src/agents/providers/mod.rs) selects the adapter. See the [agent module map](#agent-modules). |
| [`crates/hub/src/projects/`](../../crates/hub/src/projects/) | [Project Resources](../domain/project-resources.md). `git.rs` reads Git and PR information, and `watch.rs` monitors changes. |
| [`crates/hub/src/skills/`](../../crates/hub/src/skills/) | The user's Skills library: `skills` rows point at immutable `skill_revisions`. The desktop app manages it through `/api/skills` and turns skills on or off. `agent.rs` lists the skills that are on, loads one for `hub_skill`, pages its documents for `hub_skill_document`, and saves a skill an agent proposes, reading any reference documents it names from the room's project folder (`project_documents.rs`); agents cannot switch skills. The edits they can ask for are adding a script and, with `edit.rs`, changing the name, description or instructions for `hub_skill_edit` after a live approval. `documents.rs` checks and stores the reference documents of a revision in `skill_revision_files` and `skill_blobs`. `scripts.rs` does the same for scripts (`kind = 'script'`), and `run.rs` runs one for `hub_skill_run` after SHA-256 checks and either a live approval or a saved trust. `add_script.rs` saves a project file as a script for `hub_skill_script_add` after a live approval. `trust.rs` keeps the scripts a project always allows in `skill_script_trusts`. The briefing's Skills section is built in `hub/skill_list.rs`. See [Design Decisions](../design/decisions.md#skills-library). |

#### Hub Modules

The [module root](../../crates/hub/src/hub.rs) defines `Hub` and the view types. Callers continue to use `crate::hub`.

| Responsibility | Source |
| --- | --- |
| Create, list, rename, pin and delete rooms and change permission modes | [`rooms.rs`](../../crates/hub/src/hub/rooms.rs) |
| Manage labels, room defaults, Master selection and member labels | [`labels.rs`](../../crates/hub/src/hub/labels.rs) |
| Look up members, report member status and remove members | [`members.rs`](../../crates/hub/src/hub/members.rs) |
| Post and deliver messages and search history | [`messages.rs`](../../crates/hub/src/hub/messages.rs) |
| Build and acknowledge context packs and localize attachment paths | [`briefing.rs`](../../crates/hub/src/hub/briefing.rs) |
| Capture wake context, route turn replies and link plans | [`turns.rs`](../../crates/hub/src/hub/turns.rs) |
| Type the closed sets the database stores as text: `MemberStatus` and `MessageKind` | [`stored.rs`](../../crates/hub/src/hub/stored.rs) |
| Admit, cancel and save read-only answer runs | [`answer.rs`](../../crates/hub/src/hub/answer.rs) |
| Sweep expired retention windows for permission requests and delivered inbox rows | [`maintenance.rs`](../../crates/hub/src/hub/maintenance.rs) |
| Exercise Hub behavior across modules | [`tests.rs`](../../crates/hub/src/hub/tests.rs) |

#### Permission Modules

The [module root](../../crates/hub/src/permissions/mod.rs) keeps the shared types and exports used by Hub callers.

| Responsibility | Source |
| --- | --- |
| Create, list, count and expire permission requests | [requests.rs](../../crates/hub/src/permissions/requests.rs) |
| Suggest, validate and compare rules, including dangerous command checks | [rules.rs](../../crates/hub/src/permissions/rules.rs) |
| List, revoke and track saved grants across turns | [grants.rs](../../crates/hub/src/permissions/grants.rs) |
| Request approval during a turn and register waiters | [live.rs](../../crates/hub/src/permissions/live.rs) and [prompt_waits.rs](../../crates/hub/src/permissions/prompt_waits.rs) |
| Check write access and manage Full access grants | [policy.rs](../../crates/hub/src/permissions/policy.rs) and [full_access.rs](../../crates/hub/src/permissions/full_access.rs) |
| Commit the decision, deliver it to a waiter or wake the member | [decision.rs](../../crates/hub/src/permissions/decision.rs) |
| Verify permission behavior and delivery order | [tests.rs](../../crates/hub/src/permissions/tests.rs) |

#### Agent Modules

The [agent module root](../../crates/hub/src/agents/mod.rs) exports shared types and the entry points used by other Hub domains.

| Responsibility | Source |
| --- | --- |
| Discover CLIs, probe versions and sign in | [cli.rs](../../crates/hub/src/agents/cli.rs), [login.rs](../../crates/hub/src/agents/login.rs) |
| Load jobs and refresh settings at admission | [jobs.rs](../../crates/hub/src/agents/jobs.rs), [scheduler.rs](../../crates/hub/src/agents/scheduler.rs) |
| Resume, restart and replace large sessions | [session.rs](../../crates/hub/src/agents/session.rs) |
| Stop a write turn and continue it in a new permission mode | [mode_restart.rs](../../crates/hub/src/agents/mode_restart.rs) |
| Build prompts, select provider hints and dispatch to CLI adapters | [prompts.rs](../../crates/hub/src/agents/prompts.rs), [providers/mod.rs](../../crates/hub/src/agents/providers/mod.rs) |
| Manage temporary MCP files and Antigravity settings | [mcp.rs](../../crates/hub/src/agents/mcp.rs), [agy_config.rs](../../crates/hub/src/agents/agy_config.rs) |
| Execute turns and supervise interactive approvals | [turn.rs](../../crates/hub/src/agents/turn.rs), [review_rpc.rs](../../crates/hub/src/agents/providers/review_rpc.rs) |
| Remove the empty folders of a killed Codex sandbox | [mount_points.rs](../../crates/hub/src/agents/providers/codex/mount_points.rs) |
| Run a read-only answer outside the turns | [answer.rs](../../crates/hub/src/agents/answer.rs) |
| Verify scheduling, prompts, session policy and output routing | [tests.rs](../../crates/hub/src/agents/tests.rs) |

#### Task Modules

The [task module root](../../crates/hub/src/tasks/mod.rs) exports shared types, constants, and the entry points used by other Hub domains.

| Responsibility | Source |
| --- | --- |
| Validate plans, detect dependency cycles, and insert tasks (`create_tasks`) | [plan.rs](../../crates/hub/src/tasks/plan.rs) |
| Rank task assignees by label, quota, load, and dependency author | [assignment.rs](../../crates/hub/src/tasks/assignment.rs) |
| Dispatch ready tasks, rebalance pending assignments, cascade cancellations, and report plan outcomes | [dispatch.rs](../../crates/hub/src/tasks/dispatch.rs) |
| Track turn activity, decide turn outcomes, settle replies, and recover interrupted tasks | [settlement.rs](../../crates/hub/src/tasks/settlement.rs) |
| Handle agent updates, room task views, and user task actions | [actions.rs](../../crates/hub/src/tasks/actions.rs) |
| Read why a task is not progressing for the room task view | [wait.rs](../../crates/hub/src/tasks/wait.rs) |
| Keep and read the reply in which a task asked the user (`settings` key `task_question:<task id>`, written when the turn settles) | [question.rs](../../crates/hub/src/tasks/question.rs) |
| Enforce task status transitions and own every `tasks.status` write | [status.rs](../../crates/hub/src/tasks/status.rs) |
| Recheck pending harness completions when their deadlines arrive and dispatch newly eligible work | [gate_timeouts.rs](../../crates/hub/src/tasks/gate_timeouts.rs) |
| Record task evidence and review decisions within the task transaction | [Migration 030](../../db/migrations/030_software_checks.sql) stores checks and numbered review rounds. [Migration 045](../../db/migrations/045_task_retries_and_review_rounds.sql) adds the retry count, extra rounds, and skipped reviewers. The [software workflow](../../crates/hub/src/harness/profiles/software/workflow.rs) submits outcomes through the task state machine. |
| Interpret provider quota resets, track quota failures per task, and retire the former assignee's task wakes | [quota.rs](../../crates/hub/src/tasks/quota.rs) |
| Append stage and reason changes to `task_stage_history` | [stage_history.rs](../../crates/hub/src/tasks/stage_history.rs) |
| Verify plan validation, dependency dispatch, settlement, and recovery | [tests.rs](../../crates/hub/src/tasks/tests.rs) |

At admission, the scheduler captures the executing task and whether user chat woke the member. The task determines access when present. Without an executing task, a permission grant wake and the event that [continues a stopped write turn](../domain/agent-execution.md#continue-in-a-new-permission-mode) write, and every other wake is read-only. `hub_request_write` records the user requests of a read-only turn, and [write_request.rs](../../crates/hub/src/agents/write_request.rs) gives their next turn write access at admission. The writer lock covers the room and the [working tree](../../crates/hub/src/projects/git.rs) of the member's folder. The captured access selects the writer lock and provides the upper bound on project write permission and Full access. The provider receives the same decision through the agent job. A read-only Codex turn uses the restricted profile with the read-only sandbox, networking disabled, escalation set to `never`, and only the Strix MCP server enabled.

The [`hub_review_diff` tool](../../crates/hub/src/transport/mcp/review_diff.rs) accepts a working tree, commit SHA, or pull request number. It invokes a fixed Git or GitHub CLI operation in the room project and caps output at 64 KiB. A working-tree result includes untracked files that Git does not ignore. Their names come first, in a list of at most 8 KiB, then the tracked changes with their file list, then the content of the new files, so a truncated result loses new file content first. The Hub marks those files as intent-to-add in a temporary copy of the Git index, so the project's index does not change. Pull requests use a uniquely linked repository first, then the room's tracked GitHub repository, then a recognized GitHub origin. The Hub uses its local GitHub CLI credentials for that operation.

Task stage history starts at task creation (`plan`). A task awaiting a user answer enters `clarify`, scheduler delays enter `wait`, and task turn admission enters `run`. Each record uses an epoch timestamp in milliseconds. Order rows by `id` to break timestamp ties and subtract consecutive timestamps to measure intervals. For a completed or cancelled task, calculate the last interval at the second resolution of `tasks.finished_at`. Existing tasks begin recording at their next observed transition. Task deletion cascades to its history.

### Entry Points, Shared Layers, and Tests

| Path | Role and navigation |
|---|---|
| [`crates/hub/src/lib.rs`](../../crates/hub/src/lib.rs), [`crates/hub/src/main.rs`](../../crates/hub/src/main.rs) | `lib.rs::serve` opens the database and starts background loops. `main.rs` handles `strix` commands. Follow the relevant route or background loop. |
| [`crates/hub/src/transport/`](../../crates/hub/src/transport/) | [api/](../../crates/hub/src/transport/api/mod.rs) receives HTTP by resource (see the [HTTP API module map](#http-api-modules)), `mcp.rs` handles tool calls, and `mod.rs` builds the router. `auth.rs` checks the token and `Origin`. For room operations, see [Permissions and Approval](../domain/permissions.md). |
| [`crates/hub/src/storage/`](../../crates/hub/src/storage/), [`db/`](../../db/) | SQLite setup, cleanup, schema, and migrations. See [Data](#3-data) and the domain that uses the table. |
| [`crates/hub/src/text.rs`](../../crates/hub/src/text.rs), [`crates/hub/src/sync.rs`](../../crates/hub/src/sync.rs) | `text.rs` handles shared parsing for `@` mentions, PR references, and token estimation. `sync.rs` provides `lock_or_recover` for `std::sync::Mutex` poison recovery. |
| [`src-tauri/src/`](../../src-tauri/src/) | `main.rs` starts the app. `lib.rs` bridges to the Hub and registers the Canvas protocol. [`error.rs`](../../src-tauri/src/error.rs) defines typed serializable Tauri command errors (`CommandError`). [`canvas_protocol.rs`](../../src-tauri/src/canvas_protocol.rs) decodes paths, injects the size probe from [`src/canvas-probe/probe.js`](../../src/canvas-probe/probe.js), and serves artboards. `local_file.rs` reads files opened from path chips with typed `LocalFileError`. [`ui_log.rs`](../../src-tauri/src/ui_log.rs) handles `log_ui_error`, which writes a UI error to the desktop log as one bounded line. |
| [`src/`](../../src/) | `App.tsx` and `main.tsx` assemble the UI. `lib/api/` calls Tauri, with `lib/api.ts` as its entry point, and `stores/` manages refresh state. See [Frontend](#11-frontend-src) to find a screen. |
| [`crates/hub/tests/`](../../crates/hub/tests/) | `e2e.rs` exercises HTTP and MCP. `agents.rs`, `login.rs`, `memguard.rs`, and `proctree.rs` cover runtime behavior. `reply.rs` tests replies and `watch.rs` tests project monitoring. `mcp.rs` connects a local stdio MCP server and runs its tools through the Hub with stand-in provider CLIs (Unix). Domain unit tests also live next to the Rust code. |
| [`Cargo.toml`](../../Cargo.toml), [`clippy.toml`](../../clippy.toml), [`package.json`](../../package.json), [`src-tauri/`](../../src-tauri/), [`.github/`](../../.github/), [`scripts/`](../../scripts/) | Workspace, Clippy lint configuration (see [Lint Coverage](../playbooks/code/rust-clean-code.md#lint-coverage)), dependencies, desktop configuration, GitHub workflows, and build cleanup. [`index.html`](../../index.html), [`vite.config.ts`](../../vite.config.ts), and [`tsconfig.json`](../../tsconfig.json) support frontend startup and build. |
| [`.strix/canvas/`](../../.strix/canvas/), [`docs/`](../index.md) | Project artboards and the knowledge bundle. Agent startup files are at the repository root. |

#### HTTP API Modules

The [HTTP API root](../../crates/hub/src/transport/api/mod.rs) registers all `/api` routes through `router()`, defines the typed `ApiError` enum (`BadRequest` 400, `NotFound` 404, `Internal` 500 with static-kind `tracing` logs), and re-exports `SANDBOX_CSP` and `ProviderCache`.

| Responsibility | Source |
| --- | --- |
| Room lifecycle, chat, master/pin settings, permission mode, environment, and PR links | [rooms.rs](../../crates/hub/src/transport/api/rooms.rs) |
| Labels, member label updates, and member removal | [members.rs](../../crates/hub/src/transport/api/members.rs) |
| Agent launch/restart/resume and cached CLI provider probes | [agents.rs](../../crates/hub/src/transport/api/agents.rs) |
| Room task lists and user task actions | [tasks.rs](../../crates/hub/src/transport/api/tasks.rs) |
| Permission requests, approval decisions, and rule listing/revocation | [permissions.rs](../../crates/hub/src/transport/api/permissions.rs) |
| Attachment upload, download, deletion, and `SANDBOX_CSP` | [files.rs](../../crates/hub/src/transport/api/files.rs) |
| Canvas listings, sandboxed artboard HTML, and canvas comments | [canvas.rs](../../crates/hub/src/transport/api/canvas.rs) |
| Verify HTTP routes, status codes, headers, and provider cache concurrency | [tests.rs](../../crates/hub/src/transport/api/tests.rs) |

For an **Allow** button failure, start at `POST /api/permissions/{id}` in [transport/api/permissions.rs](../../crates/hub/src/transport/api/permissions.rs) and follow `Hub::decide_permission`. [Trace an Allow decision](../domain/permissions.md#trace-an-allow-decision).

For `db/migrations/018_task_result.sql`, start with the task result rule and the migration path. [Turn completion and task results](../domain/work-planning.md#turn-completion-and-task-results) · [Data](#3-data).

These paths describe `main` at the reviewed revision. A local checkout with `project_files.rs`, `ProjectPicker.tsx`, or `018_linked_attachments.sql` may also contain the work in progress for issue #65. See [Project Resources](../domain/project-resources.md). Migration `018` on the reviewed `main` revision is `018_task_result.sql`.

<a name="3-dữ-liệu"></a>
## 3. Data

Migration 051 adds local MCP storage. The [MCP storage module](../../crates/hub/src/mcp_servers/store.rs) owns `mcp_servers`, `mcp_tool_policies` and `mcp_secret_garbage`. It verifies and signs definitions and sorted policies in the write transaction. The last tool list is an unsigned display cache. Changing command, arguments or environment names clears policies. Tool policy and tool list writes name the server revision they were made for and fail if it changed. A changed tool definition moves Allow to Ask and clears the read-only mark, but keeps Block.

The [management API](../../crates/hub/src/transport/api/mcp_servers.rs) lists and creates servers at `/api/mcp-servers`. POST and DELETE on `/{id}` edit and remove the server. POST subroutes handle `enabled`, `confirm`, `policy`, `test` and `error-output`. `error-output` changes nothing: it returns `folder` and `output` for each failed process, with `null` when the process wrote no stderr. Editing, disabling and deleting stop all folders after commit. Responses include `tool_fingerprints` keyed by tool name. POST to `policy` requires the displayed `fingerprint`. A policy write checks the revision and compares this fingerprint against the hash of the cached tool's name, description and inputSchema in the same transaction using SHA-256 over recursively key-sorted JSON.

Migration 052 adds `mcp_proposals`, the servers agents [suggest](../domain/permissions.md#proposed-servers). `GET /api/mcp-server-proposals` lists them and `DELETE /api/mcp-server-proposals/{id}` dismisses one with the owner header. No route turns a proposal into a server: the desktop sends the shown definition to `POST /api/mcp-servers`.

Test resolves an existing project ID and lists tools without calling one. It reuses a running process and stops only a process it started. A concurrent call on that process may fail during cleanup and is never replayed.

The [JSON import planner](../../src/components/workspace/connections/mcpImportModel.ts) accepts local stdio entries from `mcpServers`. The [import form](../../src/components/workspace/connections/McpImportForm.tsx) sends one create or update per confirmed selection through the existing desktop routes. Each save commits independently. Successful entries leave the retry list, and the form refreshes the server list after the batch.

The internal [MCP client](../../crates/hub/src/mcp_servers/client.rs) checks the signed launch definition on a blocking thread before each request. Each server has a pool keyed by canonical project folder, or by the home folder for shared servers. A revision change retires old processes before dispatch. Initialization and the first tool list share a 60 second startup budget. A tool list notification marks the process's list unverified at once, and the Hub reads it again against the running revision. A list request or an approved call waits for that read, within the startup budget, and fails if it cannot complete; the old list is never served. Calls run concurrently with a four minute limit each. Cancellation targets the request ID. After a crash the next request starts a new process. The Hub never replays a call.

The [policy gate](../../crates/hub/src/mcp_servers/gate.rs) wraps the client for agents. `mcp_gated_call` binds a call to the turn that made it, applies the tool's policy, asks through [live.rs](../../crates/hub/src/permissions/live.rs) and dispatches with the server revision and tool fingerprint it was admitted with. An edited server is not started for an old approval, and the process that sends compares the fingerprint with its own list first, so a restarted process cannot run a redefined tool. `mcp_gated_tools` lists the tools a member may use, one result or one error line per server. [MCP tool calls](../domain/permissions.md#mcp-tool-calls) describes the checks. The `hub_mcp_tools` and `hub_mcp_call` tools in [external_tools.rs](../../crates/hub/src/transport/mcp/external_tools.rs) are its only callers. They label server output, turn a result into MCP content blocks, limit it and count it toward the session.

After ten idle minutes, on explicit stop, or when Hub shutdown starts, the Hub drops the process tree and waits for the child. Shutdown signals all pools before joining them while HTTP requests drain. A failed tool refresh leaves the previous list and running calls intact. The desktop shutdown wait remains five seconds.

Credential operations run outside the database lock. A save records a pending credential name, writes the new OS entry, then switches the reference and queues the previous entry in one transaction. Deletion queues the old entry with the row deletion. Desktop startup retries pending deletions on a blocking worker.

SQLite (rusqlite) stores data in `%LOCALAPPDATA%\Strix\strix.db`. Set `STRIX_HOME` to change the directory. The old `AgentHub` directory moves on first startup. The `Hub` owns a `Mutex<rusqlite::Connection>` and writes to the database. HTTP handlers, MCP tools and `cleanup_loop` do their database work on the Tokio blocking pool through `Hub::run_blocking`, so a slow query does not hold an async worker. Every connection sets `foreign_keys = ON` and `synchronous = NORMAL`, because SQLite does not keep these settings in the file.

For a fresh database, [`storage/db.rs`](../../crates/hub/src/storage/db.rs) uses the embedded `db/schema.sql`. For an existing database, it reads `PRAGMA user_version` and runs one ordered migration table (`MIGRATIONS`) from version 5 onward to `SCHEMA_VERSION`, wrapping each migration's SQL, any Rust hook (v10 rule revocation, v17 legacy window-member cleanup), and `PRAGMA user_version` update in a single transaction.[^storage]

- Migration `018` adds `tasks.result_msg_id` for the task result. [Task result migration](../../db/migrations/018_task_result.sql).
- Migration `019` adds `members.session_context_window` for the measured context window. [Session context window migration](../../db/migrations/019_session_context_window.sql).

- Migration `023` links a permission decision to its originating task through [permission_requests.task_id](../../db/migrations/023_permission_task.sql). The Hub copies that ID to the decision message so the next turn can resume the same task.
- Migration `034` stores the latest session handoff for each member. [Session handoff migration](../../db/migrations/034_member_handoffs.sql).
- Migration `035` adds `turn_model_usage`, the tokens and list price of each model in a Claude run, and an index on `turn_usage(room_id)`. The rows come from the `result` event's `model_usage_since_last_result`. `modelUsage` accumulates over the session and would count earlier turns again on a resumed session, so the Hub uses it only for a fresh session on a CLI that lacks the per-turn field. [Model usage migration](../../db/migrations/035_turn_model_usage.sql).
- Migration `041` removes the roles flow. It deletes rooms that still used it, then drops `members.role_id`, `messages.role_name`, `messages.to_role_id`, `permission_rules.role_id`, `rooms.writer_member_id` and `rooms.flow`, and drops the `roles`, `handoffs`, `approvals`, `room_notes`, `digests` and `project_memory` tables. [Roles flow removal migration](../../db/migrations/041_remove_roles_flow.sql).
- Migration `043` drops columns and a table that no code read. Members saved as observers become removed members first. [Unused column migration](../../db/migrations/043_drop_unused_columns.sql).
- Migration `044` moves rooms with a retired permission mode to Auto and starts a new session for members whose session belonged to the removed Antigravity worker. [Permission mode migration](../../db/migrations/044_retire_legacy_permission_modes.sql).
- Migration `045` adds the task retry count, extra review rounds and skipped reviewers. [Task retry migration](../../db/migrations/045_task_retries_and_review_rounds.sql).
- Migration `046` indexes the columns that refer to `messages` and the hourly limit lookup, so deleting a room does not scan whole tables. [Message index migration](../../db/migrations/046_index_message_references.sql).

The main tables are `projects`, `rooms`, `members`, `labels`, `member_labels`, `messages`, `inbox`, `plans`, `tasks`, `task_deps`, `permission_requests`, `permission_rules`, `attachments`, `room_digests`, `member_handoffs`, `turn_usage`, and `turn_model_usage`. `messages_fts` uses FTS5 with diacritic removal for Vietnamese search.

The seeded labels are Planning, Code, Design, Design review, Code review, and Testing. A room has at most one Master, stored as `rooms.master_member_id`.

The room list reads open rooms, project fields, and each room's count of unexpired pending permission requests in a single SQLite statement. Room detail uses the same projection. [Room summary queries](../../crates/hub/src/hub/rooms.rs).

<a name="4-giao-thức-mcp-mcp"></a>
## 4. MCP Protocol (`/mcp`)

MCP 2026-07-28 uses Streamable HTTP. Requests require `_meta` with `protocolVersion` and `clientCapabilities`, plus the `Mcp-Method` and `Mcp-Name` headers. See [Security](#9-security) for token requirements.

The Hub creates each agent's `member_key` and supplies it in the prompt and MCP configuration for each turn. Every tool requires it and reports an unknown key as an error. Issue #83 removed `hub_join`, `hub_wait`, and the manually launched invitation flow.

- Tools include `hub_read`, `hub_post`, `hub_status`, `hub_plan`, `hub_search`, `hub_history`, `hub_skill`, `hub_skill_document`, `hub_skill_run`, `hub_skill_script_add`, `hub_skill_propose`, `hub_digest_update`, `hub_session_handoff`, `hub_attach`, `hub_tasks`, `hub_task_update`, and `hub_permission_request`. `hub_mcp_tools` and `hub_mcp_call` reach the user's [external MCP tools](../domain/permissions.md#mcp-tool-calls), and `hub_mcp_propose` [suggests a server](../domain/permissions.md#proposed-servers) for the user to add. On Windows and macOS, Antigravity Auto writers can use `hub_run_command` for an exact script in the project directory. The Hub uses a live one-time approval and checks writer access again before launching PowerShell or `/bin/sh`. It bounds execution by the turn lifetime and a command timeout, using a Windows Job Object or a macOS process group to stop remaining processes. Claude Code uses `hub_permission` through `--permission-prompt-tool`. `hub_history` rereads messages by ID or range while preserving the read position and inbox. `hub_search` applies the same turn boundary to transcript and attachment matches before ranking and limiting results.[^mcp]

Limits include roughly 1,500 tokens per message, 30 sends per agent per hour by default, 25 MB per attachment, and 5 MB per canvas file. The message budget in a context pack starts at 32,000 tokens for a fresh session and 8,000 on resume. With a known model context window, it can grow to 96,000 fresh or 24,000 on resume. Fresh growth is capped at a quarter of the session rollover threshold, subject to the 32,000 floor. A fresh session receives an available room digest and half its raw message budget, with a 16,000-token floor. The digest cap is 3,000 tokens for tasks and recent files, or 4,500 with room decisions. `hub_digest_update` replaces one stored snapshot per room, up to 1,500 estimated tokens. Only the Master can update the decisions. The Hub records a room event for each update and stamps the decisions with its message ID in the same transaction. The event does not wake agents. Resumed sessions receive the latest attributed decisions from another member while the event ID exceeds their read position (#275). The author receives the snapshot in fresh sessions.

From 85% of the effective session rollover limit up to replacement, the turn prompt requests a short handoff if the member has none. The threshold follows `STRIX_SESSION_TOKENS` when configured. `hub_session_handoff` saves up to 1,500 estimated tokens for the calling member and stamps the snapshot with the latest room message ID. A fresh session sees its handoff as quoted data after the room digest or before recent messages when a digest is unavailable. The Hub subtracts the full rendered handoff, including its heading and quote markers, from the message budget. Automatic rollover retains the handoff until acknowledgement deletes the displayed snapshot. Manual Restart discards it. When usage falls below 85% of the limit, turn admission discards the handoff only after the member has read a briefing in the current session (#276).

Room details expose one `queued` entry per undelivered user message and recipient. Chat groups these entries by message ID and displays the message once above the composer while any recipient is queued. A `quota` entry carries the reset time in `retry_at`. An entry's `send_now` offers `POST /api/members/{id}/answer`, `answering` marks the message that an [answer run](../domain/agent-execution.md#answer-runs) is replying to, and `replied` one that a run already answered and that still waits. `blocked_room` names the other room whose write turn a `busy` entry waits for. `GET /api/folders/worktree?path=` says whether a room made from a folder can have a [Git worktree](../domain/rooms-and-chat.md#room-worktrees) (`available`) and which room is writing in its working tree (`busy_room`). A queued message that has a reply also shows in the timeline. Migration [028](../../db/migrations/028_turn_read_mark.sql) adds `inbox.turn_read_mark`, a message watermark recorded with delivery to an active turn. Startup, turn completion and member removal use it to link unanswered requests to Hub events. Removal does not forward a request that the running turn already read, and a stopped turn delivers nothing even when its process exits successfully. Startup clears the watermark in the same transaction as recovery; unread requests remain eligible for scheduling.

See [Rooms and Chat](../domain/rooms-and-chat.md) for routing and inbox rules.

## 5. HTTP API (`/api`)

The desktop UI uses the Tauri `api` command because the Hub rejects requests containing `Origin`. The CLI also uses the HTTP API. Management routes live in `transport/api/`.[^http-api] Error responses keep the `{"error": message}` JSON shape: `ApiError` returns HTTP `400` for invalid input and unclassified domain errors, `404` for `RoomNotFound`, and `500` for internal database, attachment storage I/O (`StorageError`), or background-task failures while logging only the static error kind via `tracing`. Tauri commands return typed `CommandError` values that serialize to the same message strings expected by the UI.

- **Rooms** use `GET` or `POST /api/rooms` (the body holds an optional `folder`, the `providers` and an optional `worktree`, which gives the room a [Git worktree of its own](../design/room-worktree-proposal.md)), `GET /api/rooms/{code}`, and `POST /api/rooms/{code}/permission-mode`. Set room-wide Full access with `permission_mode: "full_access"` and `confirm_full_access: true`. Use `DELETE /api/rooms/{code}/permission-mode` to clear that grant and restore the stored mode. With `permission_mode: "auto"`, `continue_turn: true` continues a running Full access turn in Auto instead of stopping it for good. `POST /api/rooms/{code}/permission-mode/apply` restarts the write turn that runs in an earlier mode and returns `restarted`, which is `false` when there is none; it needs `X-Strix-Owner` while Full access is on. Room details include provider limitations, the stored mode, `full_access_session`, eligible writer member IDs, `outdated_mode_member_id` and `outdated_mode` for the turn that can be restarted, and `full_access_turn`. Chat uses `GET` or `POST /api/rooms/{code}/messages`.
- **Room actions** use `POST /api/rooms/{code}/name` with a `name` field and `DELETE /api/rooms/{code}`. Rename trims the name, accepts 1–100 Unicode scalar values and returns the updated `RoomInfo`. Delete commits the removal of room records in one transaction, stops the room’s agents, then checks for exclusive uploads in `.strix/files/`. Shared and modified files stay on disk. Both routes return HTTP 404 for unknown room codes.
- **Project actions** use `POST /api/projects/{id}` with optional `name` and `folder` fields and `DELETE /api/projects/{id}`. The sidebar opens them from the project row. Update trims both fields, accepts a 1–100 character name and returns `{id, name, folder}`. A new folder must be an existing directory that no other project uses. A project named after its old folder takes the new folder's name. The move is refused while an agent of the project runs or waits for a turn. Launched agents whose folder was the project folder move with it and start a new CLI session, because Claude stores sessions per working directory. Agents in a separate worktree keep their folder. Delete removes every room of the project, open or closed, through the room deletion, then the project row and its "always" permission rules, and returns `{deleted_rooms}`. The folder stays on disk. Both routes return HTTP 404 for unknown project ids. Project folders are stored without a trailing separator, and a folder saved earlier with one still matches. `RoomInfo.folder_missing` is true when the project folder is gone from disk, and the sidebar then shows a warning on the project row that opens Change folder. [`hub/projects.rs`](../../crates/hub/src/hub/projects.rs)
- **Environment** uses `GET /api/rooms/{code}/env` (read under one database lock, like the room details), `POST /api/rooms/{code}/env/refresh`, and `POST /api/rooms/{code}/prs`.
- **Files** use `GET` or `POST /api/rooms/{code}/files`, `DELETE /api/rooms/{code}/files/{id}`, and `GET /api/files/{id}`. The upload handler also decodes Base64, hashes and writes the file on the blocking pool. The user API lists project files through `GET /api/rooms/{code}/project-files` and registers a relative path through `POST /api/rooms/{code}/files/link`. Listing uses `STRIX_GIT` when set and otherwise discovers Git on the machine.
- **Canvas** uses `GET /api/rooms/{code}/canvas`, `POST /api/rooms/{code}/canvas/comments`, and `GET /api/rooms/{code}/canvas/{page}/{file}`.
- **Agents** launch through `POST /api/rooms/{code}/agents` with `provider`, `label_ids`, `model` and `effort`. List providers with `GET /api/providers`. Member actions use `POST /api/members/{id}/restart`, `POST /api/members/{id}/resume`, `POST /api/members/{id}/labels`, and `POST /api/members/{id}/remove`. List or create labels with `GET` or `POST /api/labels`.
- **Usage limits** use `GET /api/providers/{provider}/usage`; `?refresh=1` skips the cache. The reply holds `status` (`ok`, `stale`, `not_installed`, `signed_out`, or `unavailable`), `plan`, `groups` of `windows` (`window_minutes`, `used_percent`, `resets_at` in Unix seconds), `checked_at`, and `message`. The adapters live in [`agents/usage/`](../../crates/hub/src/agents/usage/).
- **Room usage** uses `GET /api/rooms/{code}/usage`. The reply holds `models` (`provider`, `model`, `turns`, `input_tokens` including cached tokens, `cached_tokens`, `output_tokens`, `cost_usd`, which is `null` when any turn lacks it) and `unmeasured` (`provider`, `turns`) for finished runs without figures. An unknown room answers 404. [`hub/usage.rs`](../../crates/hub/src/hub/usage.rs) reads it.
- **Tasks** use `GET /api/rooms/{code}/tasks` and `POST /api/tasks/{id}` with the action `retry`, `cancel`, `done`, or `review`.
- **Permissions** use `GET /api/rooms/{code}/permissions` and `POST /api/permissions/{id}`.

<a name="6-agent-do-strix-mở-agents"></a>
## 6. Agents Launched by Strix (`agents/`)

Each provider adapter builds CLI commands and parses output.[^providers] See [Agent Execution](../domain/agent-execution.md) for scheduling and turn lifecycle, and [Work Planning](../domain/work-planning.md) for settling tasks at the end of a turn.

| Adapter | Start and resume | Output and MCP configuration |
|---|---|---|
| [Claude Code](../../crates/hub/src/agents/providers/claude.rs) | `claude -p --output-format stream-json --verbose` uses `--session-id` to start and `--resume` to reconnect. | Reads the `result` event. `--strict-mcp-config` uses a per-turn file derived from `claude-mcp.json`. `TempMcpConfig` keeps the file for the turn and removes it afterward. |
| [Antigravity](../../crates/hub/src/agents/providers/antigravity.rs) | `agy -p` with `--output-format stream-json` and `--mode accept-edits`. Uses `--conversation` to resume. | Reads `response` and the conversation ID from the result. The Hub registers Strix in Antigravity's MCP configuration at startup. |
| [Codex](../../crates/hub/src/agents/providers/codex.rs) | `codex exec --json` starts a thread. `codex exec resume <id> --json` resumes it. | Reads `item.completed` events whose item type is `agent_message`. The Hub supplies process-specific MCP configuration and passes the token through the environment. This command and the app-server used in Auto set Strix tools to be [called directly](../design/decisions.md), so a call that waits for the user is not handed back to the model. |

On Windows, the Job Object in `agents/proctree/win.rs` stops the process tree at the end of the turn and limits memory per process. On macOS and Linux, each provider leads its own process group. Stopping a turn kills that group and the processes below it, including shell tools in groups of their own and what they left in the background after they exited. Linux makes the provider a child subreaper, so an orphan stays below it in the parent IDs. Linux also runs each process tree in a systemd scope that limits its total memory, described in [Memory Limit on Linux](#memory-limit-on-linux). An orphan that exits during the turn can then stay a zombie until the provider exits, so a script that waits for its PID to disappear would keep waiting. macOS has no equivalent, so `agents/proctree/watch.rs` records the processes of a turn from kqueue fork events while it runs. Known gaps: when the provider exits by itself, only its group is killed, so a tool in another group can outlive it. On macOS, a parent that exits before its child can be listed, as in a double fork, can leave that child unrecorded. A process that another service starts on request, such as through `open` or `launchctl`, is not below the provider on either system.

When the Hub stops (app exit, or Ctrl-C, SIGTERM or SIGHUP for `strix serve` and, on macOS and Linux, for the desktop app), the agent loop cancels its turns and waits up to three seconds for their processes. The app waits up to five seconds for the Hub. These turns stay recorded as running, and the next start reports the interruption and recovers their tasks. A Hub that is killed, for example with SIGKILL, cannot stop its agents on macOS or Linux.

Before dropping in-memory activity, the runner stores duration, tool calls, steps, and tool usage in `tasks`.

The Hub registers the turn while holding the database lock used by permission mode changes. Codex correlates approval cards with request and item IDs within the active thread and turn. Migration v22 adds nullable `permission_requests.delivery`. A resolved request plus a completed or failed item confirms delivery. Startup marks interrupted sends unconfirmed.

The Hub records a declined Claude Auto action on the active turn until task settlement. Cancellation and startup recovery both consult the temporary `pending_assignments` view to find an undelivered assignment for the same task.

Code that queues work calls `Hub::wake`, which notifies `Hub::scheduler_wake`. `agent_loop` waits on that signal, on finished turns and on a two-second tick. It reads the room permission mode, member write eligibility, and inbox, and checks the writer lock and the free slots, under one database lock. A turn that must wait creates no Tokio task and holds no slot. Write turns and read turns have three slots each. Migration v24 removes Plan room mode by converting existing Plan rooms to Auto and restoring deferred inbox wakes. The turn snapshot drives the provider launch, task admission, and Hub approval callbacks. Codex Auto turns and restricted Codex turns run through App Server. A full preview marks `summary_seen_version` as -2, which still requests a full briefing after disconnect. A refresh during the request resets it to -1 and survives acknowledgement. Successful Codex App Server turns use the same session growth estimate as CLI turns when rollout data is unavailable. See [Permissions and Approval](../domain/permissions.md#room-permission-mode) for mode availability.

For Antigravity CLI turns, the Hub estimates session growth from the launch prompt, raw `result.response`, and successful text results from `hub_read`, `hub_history`, `hub_review_diff`, `hub_search`, `hub_skill`, and `hub_skill_document`, plus the replies of `hub_mcp_tools` and `hub_mcp_call`, errors included, with 1,600 tokens per returned image. The runner counts non-Strix tool steps, `hub_mcp_call` among them, from live `step_update` events, excluding plan updates. It counts each step index once within each conversation and estimates 1,000 tokens per step for unseen output. The runner reads those counts before it clears turn activity. On a CLI timeout it records the available size measurement only if the member still has the session ID that started the turn. Stop and Restart follow the cancellation path. If no CLI result parses, it uses the larger of 10,000 tokens and the measured content. The CLI's cumulative `usage` figures repeat context across model calls, so the Hub excludes them from session growth. Antigravity CLI rollover uses the default limit of 150,000 tokens unless `STRIX_SESSION_TOKENS` overrides it.

Claude Auto checks the restricted profile before it builds the turn command. The adapter snapshots the user and project permission restrictions, adds required review rules, and passes the result in `--settings` on both start and resume. `TempMcpConfig` exposes the Strix server for the life of the turn. The `hub_permission` callback keeps the action pending until the one-time decision or expiration. Denials reported in the final CLI result block implicit task completion without opening a second card.

For `hub_run_command`, the Hub drains stdout and stderr concurrently. It returns the first 64 KiB of each stream and marks each truncated stream with `[truncated]`.

The opt-in test `live_room_auto_review` runs an Auto edit with the signed-in Claude Code and Codex accounts in a disposable project. Run `cargo test -p strix-hub --lib live_room_auto_review -- --ignored`. Set `STRIX_TEST_AGY_OAUTH=1` to include Antigravity. The test consumes provider credits.

`agents/login.rs` opens sign-in sessions through a PTY for all three CLIs. Tauri sends `login-event` to the Connections screen. The Hub locates the CLI using `STRIX_CLAUDE_CMD`, `STRIX_AGY_CMD`, or `STRIX_CODEX_CMD`, PATH, and standard installation directories. Claude also accepts the legacy `STRIX_SECRETARY_CMD`.

Tauri tracks one login attempt per provider. Its registry checks the attempt and attaches the PTY session under the same lock. Canceling or replacing an attempt removes its entry under that lock. Tauri cancels the displaced PTY after releasing the lock because cancellation can synchronously call the completion callback. [Desktop login registry](../../src-tauri/src/login_sessions.rs).

### Memory Limit on Linux

[`proctree::spawn`](../../crates/hub/src/agents/proctree.rs) moves each new process into its own scope of the user's systemd before the program starts, so everything it starts is in the scope too. This covers provider turns, answer runs, reviewed commands, local MCP servers and the Git commands for worktrees.

- The limit is 8192 MB of memory for the whole tree, plus one eighth of that as swap. `STRIX_MEM_LIMIT_MB` changes it, and `off` or `0` removes it.
- All trees together may use 75% of the physical memory, plus one eighth of that as swap. Their scopes are in the slice `app-strix.slice`, which every Hub of the user shares. `off` or `0` removes this limit too. systemd keeps the setting of the slice until the user logs out.
- The kernel kills a process inside the scope when the tree reaches its limit, usually the largest one. When the shared limit is reached, that is the largest process of any tree. `OOMPolicy=continue` keeps the other processes running, so the provider sees a failed command and can go on.
- The note in the log, or in the error of a failed turn, tells which of the two limits was reached. If the provider itself is killed, the error names both as possible causes.
- Without a systemd user manager, `busctl`, cgroup v2 or the scope property `OOMPolicy`, the Hub logs a warning and runs the process without a limit.

## 7. Project Watcher (`projects/watch.rs`)

`watch_loop` checks canvas files and Git for active rooms concurrently and waits for those local checks. Pull request checks run in a separate bounded set of tasks that the loop does not wait for. See [Project Resources](../domain/project-resources.md#git-and-pull-request-monitoring) for limits and timing. The separate `cleanup_loop` in `storage/maintenance.rs` removes old data.

## 8. Attachments and Canvas (`rooms/files.rs`)

See [Project Resources](../domain/project-resources.md) for selecting and storing files. The Hub serves `.html` artboards and rejects page names containing `..`. The `strixcanvas://` protocol returns a sandbox CSP through `SANDBOX_CSP` in `transport/api/files.rs` (re-exported by `transport/api/mod.rs`). Artboards run in an iframe with `sandbox="allow-scripts"`, without `allow-same-origin` or external network access. Because the CSP blocks external stylesheets, `read_canvas` inlines the kit declared by `<meta name="strix:kit">` from `_kit/` (see `load_kit` for the path, size, and `</style` checks), so the API and `strixcanvas://` serve the same bytes. `rooms/design_rules.rs` holds the shared kit rule, the kit class extractor, and the artboard lint that `projects/watch.rs` runs on changed artboards. Attachments use `Content-Security-Policy: sandbox` and `nosniff`.

<a name="9-bảo-mật"></a>
## 9. Security

- `/api` and `/mcp` require `Authorization: Bearer <token>` and reject requests with `Origin`. The user token is in the `token` file in the Strix data directory. Agents get a separate token, generated at each Hub start, that only opens `/mcp`. Enabling Full access, or applying it to a running turn, also requires the desktop app's in-memory key in `X-Strix-Owner`.
- Canvas HTML is rendered in a sandboxed iframe. Chat Markdown becomes React elements, and raw HTML appears as text.
- Strix reuses the existing sign-in sessions for `claude`, `agy`, `codex`, and `gh`.
- Full access uses the provider's native session arguments after the Hub rechecks the in-memory writer grant. Antigravity's `--dangerously-skip-permissions` applies only to older rooms without a stored permission mode whose workflow mode is `auto`.

## 10. Strix CLI

Use `strix --help` to list commands. The [CLI entry point](../../crates/hub/src/main.rs) prints the help and handles startup. With no command or with `serve`, it starts the Hub using the same data directory and port settings. [Command definitions](../../crates/hub/src/cli/args.rs) use clap derive. [Response types](../../crates/hub/src/cli/responses.rs) describe the Hub fields the CLI displays. [CLI tests](../../crates/hub/tests/cli.rs) check help text, exit codes, startup and HTTP requests.

The [README](../../README.md#run-the-hub-from-the-windows-cli) shows how to start the Hub and use a room.

<a name="11-giao-diện-src"></a>
## 11. Frontend (`src/`)

The frontend uses React 19, TanStack Query, TypeScript, Vite, `marked`, and bundled Be Vietnam Pro and JetBrains Mono fonts. A single QueryClient caches Hub reads in the desktop window. Room data, messages, files, permissions, plans and artboards have separate keys scoped by room code. The provider catalog and labels have shared keys. Connections updates the cached provider entry after checking sign-in status. Queries can reach the local Hub while the device is offline.

Snapshot polling uses `stores/hubQueries.ts`. While the window is hidden, messages, tasks and permission requests refresh every 15 seconds and the other polls pause. Every active query refreshes when the window becomes visible again. A window that is visible without focus keeps its normal intervals. A post-write reload supersedes older reads for the same key and waits for an accepted result. Provider edits keep their write and reload state in the room's query cache so the reload can finish while the room view is closed. Chat reads newer messages after the last cached message ID. Opening a room with a cached feed displays its history while fetching new messages. Drafts, form selections and sign-in events remain local to their feature.

- `lib/api.ts` re-exports the Hub types, helpers and the `hub` object. The modules in `lib/api/` hold the types and calls for one resource each (`rooms`, `members`, `labels`, `messages`, `tasks`, `permissions`, `files`, `env`, `canvas`, `providers`, `diagnostics`, `mcpServers`); `client.ts` sends the `api` command and `format.ts` holds display helpers. Components import from `lib/api`.
- `main.tsx` wraps the app in `shared/ErrorBoundary.tsx`, which shows a reload screen when rendering fails. It and the window `error` and `unhandledrejection` handlers (`lib/uiErrors.ts`) send the message, stack and view kind to `log_ui_error`. `lib/uiErrorReport.ts` redacts tokens, `data:` URLs, long secrets and long quoted text, and limits size and rate.
- `App.tsx` owns sidebar visibility. `navigator/AppHeader.tsx` provides the header toggle, the settings menu (theme, and zoom through `lib/zoom.ts`, which also handles the zoom shortcuts and Ctrl/Cmd + wheel) and, through `WindowControls`, the window buttons. `navigator/Nav.tsx` provides the left navigation. `workspace/Room.tsx` renders room controls into the shared header and places Room info, Canvas and the preview panel beside the chat. `workspace/room/` holds the header markup (`RoomHeader`), the chat section (`ChatPane`, `RoomChat`) and preview wiring (`RoomPreview`, `useRoomPreview`), the room's reads (`useRoomData`), the permission-mode save (`usePermissionMode`) and what the chat shows of it (`useRoomPermissionMode`), the rules for which side panels show and slide (`sidePanels`), their state (`useSidePanels`) and the slide itself (`panelSlide`).
- `styles.css` only imports the files in `src/styles/`, split by UI area (`base`, `shell`, `chat`, `overlays`, `room-info`, `canvas`, `lobby`, `inspector`, `task`, `files`, `skills`, `mcp`). The import order sets the cascade.
- `canvas-probe/probe.js` runs inside each artboard iframe, not in the React app. The desktop app embeds it at compile time and injects it as it serves the artboard. `lib/canvasProbeMessage.ts` types the messages it posts to `useCanvasViewport`.
- `shared/Splitter.tsx` resizes the sidebar, and the chat against Canvas from either side of Room info. The lobby and inspector use `providers/LabelPicker.tsx` to assign labels to providers.
- `workspace/MessageMarkdown.tsx` turns block tokens into React elements. `workspace/markdown/` holds inline tokens and file chips, code blocks, tables and the Raw and Copy buttons. `markdown/CanvasLink` turns an artboard path in chat text into a chip that asks Room to open Canvas on it; `lib/canvasRef.ts` decides which paths name an artboard.
- `workspace/preview/` holds the preview panel beside the chat. `Room` owns what it shows and moves focus to it when the user opens something. `PreviewPanel` is the panel: it picks the content for a file, table or diagram and closes on Escape. `previewItem.ts` defines the content types and their keys, the context that lets chat controls open the panel and show which one is open, and `focusTrigger`, which focuses a clicked control so closing can return to it. `PreviewHead` is the title row with Close, `ImageStage` zooms images and diagrams, `MarkdownPreview` renders a Markdown file in a sandboxed iframe, and `ExpandButton` opens a table or diagram in the panel, or in a dialog outside a room.
- `workspace/TaskBlock.tsx` groups each plan's messages and attachments by task ID once per message list. The modules in `workspace/task/` render task rows, status, provider conversations, and file buttons.
- `workspace/Canvas.tsx` owns page and artboard selection. In `workspace/canvas/`, `useCanvasViewport` handles zoom, fitting, and iframe messages, `usePanDrag` drags the view, `useCommentDraft` and `useAskDesigner` own the two drafts, `CanvasBar`, `PageMenu`, `CanvasToolbar` and `ZoomControls` are the controls, `groupBoards` arranges artboards into topic and device groups, `BoardList` lists them, `BoardGroups` lays them out, and `Artboard` and `BoardFullscreen` render the preview and interactive views.
- `workspace/Lobby.tsx` composes the New room screen. `workspace/lobby/` holds the task box (`TaskComposer`), the folder and agent menus, the failure and team notices (`LobbyFailureMessage`, `TeamNotices`), the hook that reads room defaults, the CLI catalog and labels through React Query and resolves the team from data read for that visit (`useRoomTeam`), the Full access confirmation (`useFullAccessGrant`), the team rules (`roomProviders.ts`), the steps that open a room (`openRoom.ts`) and the setup that survives leaving the screen (`newRoomDraft.ts`).
- `lib/viewMemory.ts` stores the last room, the sidebar state and each room's open side panels for the next launch.
- `workspace/Connections.tsx` renders CLI status. `workspace/connections/` renders provider rows and the sign-in panel, and `useProviderLogin` owns the sign-in session. `lib/login.ts` holds the sign-in commands and event subscription.
- In `workspace/connections/`, `McpServers` reads the MCP servers and picks the project for Test. `McpProposals` reads the suggested servers and adds or dismisses one. `McpServerRow` owns one server's enable, test, confirm and remove, `McpServerSummary` and `McpServerDetails` are its collapsed line and opened body, `McpServerForm` adds or edits it, and `McpToolList` sets each tool's rule. `mcpServerModel.ts` holds the pure rules: the effective tool rule, the form's draft, state text and the project list.
- `workspace/Skills.tsx` composes the Skills library. In `workspace/skills/`, `useSkillReads` reads the list and the shown skill, `useSkillSwitch` saves the on/off switch, `skillCache.ts` writes saves, archives and restores into the query cache, `SkillList` and `SkillListStatus` are the list pane, and `SkillDetailPane` picks the editor or the state that stands in for it. `SkillEditor` owns the save, discard, archive and restore flows: `useSkillDraft` holds the saved revision, typed text and Hub errors, `useSkillDraftFiles` and `useDraftFiles` the documents and scripts, `useWriteAction` the running write, and `useCopyDraft` the clipboard copy. `SkillEditorHeader`, `ConflictNotice`, `SkillTextFields`, `DraftFilesSection` and `SkillEditorFooter` are its parts, `skillDraft.ts` holds the pure draft rules, and `SkillRevisionModal` shows the revision a reply used.
- `workspace/` contains `Lobby` for creating rooms, `Room` for the room header and layout, and `Chat`, `Canvas`, `Connections`, and `Skills`. `Chat` composes the parts in `workspace/chat/`: `Timeline` renders messages and cards (`useVirtualRows` mounts only the history rows near the viewport), `MessageImages` owns how a message's pictures look (one tile, or a stack that fans out) while `MessageAttachments` shows the file cards, `Composer` owns the typed text, and the `useAttachments` and `useMentions` hooks handle upload and mention state. `attachmentDrafts` keeps each room's unsent files and send in flight outside React, so they survive leaving the room. `QuestionPrompt` sits above the message box and answers the tasks that wait for the user, `useQuestions` remembers the dismissed and answered ones for the app session, and `lib/questionOptions.ts` reads the choices from the question's table.
- `Room` owns the room, environment, file and permission snapshots. Chat reports message, attachment and task changes so Room can refresh the affected snapshots. Canvas receives the project folder from Room and polls artboards. Chat polls task plans and renders standalone task messages when the task snapshot is unavailable. `Timeline` recalculates its items when messages, permissions, plans or task visibility change.
- `inspector/` contains `RoomInfoPanel` with `PullRequests` for folders, branches, repositories, changes, agents, and permissions, `ProvidersMenuPopover` with `ProviderItem`, `ProviderMemberItem` and `AddProviderItem` for adding and managing room agents (the last two pick a model and effort with `ModelEffortControls`, whose options come from `modelChoice.ts` and whose fields are in `ModelField` and `EffortField`), `UsagePopover` with `RoomUsageSection`, and `FileViewer`. `FileViewer` is the file content of the preview panel: it reads an attachment or local file and shows it as numbered text, a Markdown preview or an image.

## 12. Build, Run, and Test

See [desktop setup](../../README.md#desktop-app) and [test commands](../playbooks/agent-guidance.md#testing).

### Poisoned Mutex and Panic Policy

Production Rust code has no `unwrap()` or `expect()` calls and no production `#[allow(clippy::unwrap_used)]` or `#[allow(clippy::expect_used)]` overrides. `[workspace.lints.clippy]` in [Cargo.toml](../../Cargo.toml) sets `unwrap_used` and `expect_used` to `warn`, while [clippy.toml](../../clippy.toml) and crate-level attributes in `crates/hub/tests/` allow them in test code. The workspace also warns on `panic!`, `todo!`, `unimplemented!` and `unreachable!`, and on a direct `Mutex::lock`. See [Lint Coverage](../playbooks/code/rust-clean-code.md#lint-coverage). If desktop startup fails to build the Tauri application in [src-tauri/src/lib.rs](../../src-tauri/src/lib.rs), it logs `event = "tauri_startup_build_failed"`, cancels the embedded Hub and login sessions, flushes logs, and exits with a non-zero status.

All `std::sync::Mutex` locks follow one poison-recovery policy: [`lock_or_recover`](../../crates/hub/src/sync.rs) in `strix-hub` (and the matching `LoginSessions::lock` helper in [src-tauri/src/login_sessions.rs](../../src-tauri/src/login_sessions.rs)) logs a `tracing::warn!` event with only the static lock name, clears the poison flag so each panic logs once, and recovers the guard via `PoisonError::into_inner()`. A panic inside one agent turn or HTTP request must not cascade and take down the entire Hub process. Locking order and lock ownership are unchanged.

## 13. Status and Remaining Work

See the [design decisions](../design/decisions.md) for implementation status and remaining limits.

[^workspace]: [Cargo.toml](../../Cargo.toml) declares the workspace crates.
[^hub-entry]: [`serve` and `start_background`](../../crates/hub/src/lib.rs) start the Hub and its background loops.
[^tauri-bridge]: [`call_raw` and `api`](../../src-tauri/src/lib.rs) turn Tauri commands into local HTTP requests.
[^storage]: [`SCHEMA_VERSION` and `prepare`](../../crates/hub/src/storage/db.rs) define database setup and upgrades.
[^mcp]: [The MCP tools](../../crates/hub/src/transport/mcp.rs) receive requests and call the Hub.
[^http-api]: [The HTTP API router](../../crates/hub/src/transport/api/mod.rs) maps routes to resource handlers.
[^task-modules]: [Task modules](../../crates/hub/src/tasks/) share the existing `tasks` exports and `Hub` methods.
[^permission-modules]: [Permission modules](../../crates/hub/src/permissions/) share the existing Hub API.
[^providers]: [CLI adapters](../../crates/hub/src/agents/providers/) build commands, parse output, and identify sessions.
