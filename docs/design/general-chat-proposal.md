---
type: Design
title: General Chat Proposal
description: Let New Room open a general chat room without a project folder, backed by an isolated per-room scratch directory.
tags: [rooms, general-chat, permissions, files, ui]
status: draft
---

# General Chat Proposal

New Room can open a **General** room that is not tied to any project folder. Agents start in a per-room scratch directory that Strix owns, next to its data directory, so provider CLIs have a valid working directory and user uploads work outside any repository. The agents can still write and operate elsewhere on the user's computer when the room's permission mode allows it (see [Turn Access](#turn-access-permissions-and-external-mcp)). Project-only features (Git, pull requests, worktrees, Canvas, project file picker, project-scoped MCP servers, and saved project rules) stay off for General rooms.

Facts come from `main` at `08233ec`. "Yes" under Verified means read in the source. Nothing was run.

## Request

> Đôi khi tôi muốn chat về một chủ đề chung chung không liên quan dự án củ thể thì làm sao
> Không có lựa chọn chat general nhỉ

> Viết spec cho tính năng General chat

Answers to the open questions (room message #2078):

> 1. Có quyền ghi và thao tác trên máy tính của tôi
> 2. Đồng ý
> 3. Nằm dưới cùng
> 4. Đồng ý

## Goals and Non-Goals

| Goal | Non-goal |
| --- | --- |
| Open a room without selecting a local project folder, from New Room or the sidebar. | Moving an existing General room into a project, or detaching a project room into General. |
| Start General agents outside any repository: their working directory has no `AGENTS.md`, `.codegraph`, `.agents`, Git status, or cross-room writer lock. | Confining General agents to the scratch directory, or changing provider read-only security profiles (for example, adding web access to read-only turns). |
| Keep user image/file uploads, previews, `hub_attach`, multi-provider discussions, and skills usable in General rooms. | Supporting Canvas, Git worktrees, pull requests, `hub_review_diff`, or `@file` project linking in General rooms. |
| Clean up a General room's scratch directory automatically when the room is deleted. | Adding a CLI flag to `strix room new` in the first milestone. |
| Require no database schema migration if existing `rooms` columns already model the state cleanly. | Syncing General chat history across machines. |

## Current Rules

| ID | Rule | Source | Verified |
| --- | --- | --- | --- |
| C1 | `POST /api/rooms` rejects a missing or blank `folder` with `"Choose a project folder"`. | `create_room` in [transport/api/rooms.rs](../../crates/hub/src/transport/api/rooms.rs), `Hub::create_labels_room` in [hub/labels.rs](../../crates/hub/src/hub/labels.rs) | Yes |
| C2 | Adding a provider to a room later rejects a room whose `COALESCE(r.folder, p.folder)` is empty with `"Choose a project folder before launching an agent"`. | `Hub::launch_labels_agent` in [agents/jobs.rs](../../crates/hub/src/agents/jobs.rs) | Yes |
| C3 | `rooms.project_id` is nullable and `rooms.folder` holds an optional per-room folder, currently set only for Git worktree rooms alongside `rooms.worktree`. | `rooms` table in [db/schema.sql](../../db/schema.sql), `create_worktree_room` in [hub/worktree.rs](../../crates/hub/src/hub/worktree.rs) | Yes |
| C4 | `RoomInfo.work_folder` reads `r.folder` directly, and the UI treats `work_folder != null` as a Git worktree room. | `RoomInfo::select_sql` in [hub.rs](../../crates/hub/src/hub.rs), [RoomHeader.tsx](../../src/components/workspace/room/RoomHeader.tsx), [Nav.tsx](../../src/components/navigator/Nav.tsx) | Yes |
| C5 | `room_folder_in`, `work_folders`, `RoomUploads::of_room`, `attachment_references`, and `active_rooms` use `INNER JOIN projects p ON p.id = r.project_id`, so a room with `project_id IS NULL` yields no folder even if `rooms.folder` is set. | [hub/room_folder.rs](../../crates/hub/src/hub/room_folder.rs), [hub/briefing.rs](../../crates/hub/src/hub/briefing.rs), [rooms/files.rs](../../crates/hub/src/rooms/files.rs), [projects/watch.rs](../../crates/hub/src/projects/watch.rs) | Yes |
| C6 | One helper (`Hub::room_folder`) serves both attachment storage (`attach`, `upload_user_file`, `delete_unsent_file`, `attachment_content`) and project-only features (`canvas`, `canvas_file`, `canvas_comment`, `project_file_root`, `skills::project_root`, `hub_review_diff`). | `Hub::room_folder` in [hub/room_folder.rs](../../crates/hub/src/hub/room_folder.rs) and its 10 call sites | Yes |
| C7 | Every provider CLI (`claude`, `codex`, `agy`) launches with `.current_dir(&job.folder)` where `job.folder` comes from `members.folder`. Claude also keys session transcripts by that directory. | `build_command` in [claude.rs](../../crates/hub/src/agents/providers/claude.rs), [codex.rs](../../crates/hub/src/agents/providers/codex.rs), [antigravity.rs](../../crates/hub/src/agents/providers/antigravity.rs), `load_job_row` in [agents/jobs.rs](../../crates/hub/src/agents/jobs.rs) | Yes |
| C8 | `writer_lock_holder` checks same-room lock first, then `git::working_tree(&job.folder)`. When `working_tree` returns `None`, no cross-room lock applies. | `writer_lock_holder` in [agents/scheduler.rs](../../crates/hub/src/agents/scheduler.rs) | Yes |
| C9 | A user chat turn starts read-only (read-first). In a read-only turn, Claude gets `Read,Grep,Glob` only (no web or shell), Antigravity denies web/write/command, and Codex runs read-only with cached search. `hub_request_write` reruns the request as a write turn. | `set_admitted_access` and `request_write` in [agents/write_request.rs](../../crates/hub/src/agents/write_request.rs), `configure_permissions` in [claude.rs](../../crates/hub/src/agents/providers/claude.rs), `READ_ONLY_DENIES` in [antigravity.rs](../../crates/hub/src/agents/providers/antigravity.rs) | Yes |
| C10 | Saved permission rules and project skill script trusts require a project. `Grant::save` needs `project_id` for **both** `Always` and `Once`, because `permission_rules.project_id` is `NOT NULL`. Only live provider-approval cards (`provider_approval = true`) allow `Once` without one. Rule cards come from `add_requests_in` (`hub_permission_request`, Claude prompts outside `Auto`, and turn-result denials); `request_permission` refuses Codex and Claude in `Auto` only. | [permissions/requests.rs](../../crates/hub/src/permissions/requests.rs), [permissions/live.rs](../../crates/hub/src/permissions/live.rs), [permissions/decision.rs](../../crates/hub/src/permissions/decision.rs), [skills/trust.rs](../../crates/hub/src/skills/trust.rs), [db/schema.sql](../../db/schema.sql) | Yes |
| C11 | `grant_full_access` checks only whether the open room has at least one eligible writer; it does not check whether the room has a project. | `Hub::grant_full_access` in [permissions/full_access.rs](../../crates/hub/src/permissions/full_access.rs) | Yes |
| C12 | `mcp_caller` passes `members.folder` to all enabled external MCP servers, so a per-project server spawns a process rooted at that directory. | `Hub::mcp_caller` in [mcp_servers/gate.rs](../../crates/hub/src/mcp_servers/gate.rs) | Yes |
| C13 | Turn prompts always state `"The project folder is your current working directory."`, read-only hints name `hub_review_diff`, and Design members receive `design_kit_section`, which already writes a "no project folder" line when `room_folder_in` returns `None`. | `prompt` in [agents/prompts.rs](../../crates/hub/src/agents/prompts.rs), `permission_hint` in [agents/providers/mod.rs](../../crates/hub/src/agents/providers/mod.rs), `design_kit_section` in [hub/briefing.rs](../../crates/hub/src/hub/briefing.rs) | Yes |
| C14 | `Hub::room_defaults` copies enabled providers, Master, labels, model, and effort from the single most recently created room (`ORDER BY id DESC LIMIT 1`). | `Hub::room_defaults` in [hub/labels.rs](../../crates/hub/src/hub/labels.rs) | Yes |
| C15 | New Room requires `cleanFolder != null`, defaults `draft.folder == null` to `recentFolders()[0]`, and `FolderPicker` only lists recent folders and the OS directory dialog. | [Lobby.tsx](../../src/components/workspace/Lobby.tsx), [FolderPicker.tsx](../../src/components/workspace/lobby/FolderPicker.tsx), [newRoomDraft.ts](../../src/components/workspace/lobby/newRoomDraft.ts) | Yes |
| C16 | The sidebar already groups rooms with `project_id == null` under `"No folder"`, sorted after all projects, with no project actions. | [Nav.tsx](../../src/components/navigator/Nav.tsx) | Yes |
| C17 | [RoomChat.tsx](../../src/components/workspace/room/RoomChat.tsx) passes `hasFolder = info ? !!info.folder : undefined`. When it is `false`, `useMentions` hides project `@file` suggestions, `Composer` disables `From project folder` with the hint `"Set a project folder for this room to link files."`, and `useAttachments.addFiles` **rejects every upload, paste, and drop** with `"Room has no project folder yet; choose a folder to attach files."`. `RoomHeader` still renders `"No folder"`, the Room info button, and the Canvas button. | [RoomChat.tsx](../../src/components/workspace/room/RoomChat.tsx), [useMentions.ts](../../src/components/workspace/chat/useMentions.ts), [Composer.tsx](../../src/components/workspace/chat/Composer.tsx), [useAttachments.ts](../../src/components/workspace/chat/useAttachments.ts), [RoomHeader.tsx](../../src/components/workspace/room/RoomHeader.tsx) | Yes |
| C18 | `Hub::delete_room` removes exclusive user uploads from `.strix/files/` and removes an unused Git worktree, but does not remove a non-worktree `rooms.folder`. | `Hub::delete_room` and `Hub::purge_room` in [hub/rooms.rs](../../crates/hub/src/hub/rooms.rs) | Yes |

## Design

### Stored State and Scratch Directory

No database migration is required. A General room uses the existing `rooms` schema with a distinct combination of columns:

| Room kind | `rooms.project_id` | `rooms.worktree` | `rooms.folder` | `members.folder` |
| --- | --- | --- | --- | --- |
| Project room | `Some(project_id)` | `NULL` | `NULL` | `projects.folder` |
| Worktree room | `Some(project_id)` | `Some(root)` | `Some(work_dir)` | `rooms.folder` |
| General room | `NULL` | `NULL` | `Some(<general_root>/<code>)` | `rooms.folder` |

- `Hub` stores a `general_root: PathBuf`, a **sibling** of the data directory named after it: `general_root_for(data_dir)` returns `<data_dir>-general` (for example `~/.local/share/Strix-general`, or `%LOCALAPPDATA%\Strix-general`; with `STRIX_HOME` set, `<STRIX_HOME>-general`). It must not be inside `data_dir()`: `prepare_script_run` calls `ensure_outside_data_dir(&job.folder)` in [skills/run.rs](../../crates/hub/src/skills/run.rs), which would refuse every `hub_skill_run` in a General room, and that check is skipped under `cfg!(test)`, so tests would not catch it. `general_root_for` is a pure helper with its own test. Tests point `general_root` at a temporary directory so they never touch the user's files.
- Below, **General room** means `rooms.project_id IS NULL AND rooms.folder IS NOT NULL`. A legacy or test room with neither a project nor a folder is not a General room and keeps today's behavior.
- Every General room gets its own empty scratch folder `<general_root>/<code>`. It is never initialized as a Git repository and contains no `AGENTS.md`, `CLAUDE.md`, `.codegraph`, or `.agents` configuration.
- `RoomInfo::select_sql` selects `CASE WHEN r.worktree IS NOT NULL THEN r.folder END` for `work_folder`. A General room therefore reports:
  - `project: null`
  - `project_id: null`
  - `folder: null`
  - `work_folder: null`
  - `folder_missing: false`
  - `work_folder_missing: false`
- Add a derived boolean `general: bool` on `RoomInfo` (`r.project_id IS NULL AND r.folder IS NOT NULL`), so the UI does not have to infer the room kind.
- `Hub::environment` (`GET /api/rooms/{code}/env`) returns `folder: null`, `project: null`, `project_id: null`, `git: null`, `prs: []` for a General room (it never exposes the internal `<general_root>/<code>` path as a user project folder).

### Splitting Storage Folder from Project Folder

Replace the single overloaded `Hub::room_folder`, and the connection-level `room_folder_in` under it (used by `design_kit_section`), with two explicit helpers in [hub/room_folder.rs](../../crates/hub/src/hub/room_folder.rs):

| Helper | SQL | Returns `Some` for | Used by |
| --- | --- | --- | --- |
| `room_storage_folder` | `SELECT COALESCE(r.folder, p.folder) FROM rooms r LEFT JOIN projects p ON p.id = r.project_id WHERE r.id = ?1` | Project, Worktree, and General rooms | `Hub::attach`, `Hub::upload_user_file`, `Hub::delete_unsent_file`, `Hub::attachment_content`, `RoomUploads::of_room`, `attachment_references`, `work_folders` in [briefing.rs](../../crates/hub/src/hub/briefing.rs) |
| `room_project_folder` | `SELECT COALESCE(r.folder, p.folder) FROM rooms r JOIN projects p ON p.id = r.project_id WHERE r.id = ?1` | Project and Worktree rooms only (`None` for General) | `Hub::canvas`, `Hub::canvas_file`, `Hub::canvas_comment`, `Hub::project_file_root`, `Hub::project_root` in [skills/agent.rs](../../crates/hub/src/skills/agent.rs), `hub_review_diff`, `design_kit_section`, `Hub::active_rooms` |

Switching helpers is not enough for two paths:

- `Hub::canvas_comment` in [rooms/files.rs](../../crates/hub/src/rooms/files.rs) falls back to `CANVAS_DIR` when there is no folder and posts the comment. It must fail with `"The room has no project folder"` when `room_project_folder` returns `None`.
- PR linking writes `room_prs` from a PR URL alone. In [projects/watch.rs](../../crates/hub/src/projects/watch.rs), `link_prs_from_text` (called for chat messages and turn replies) does nothing for a General room, and `link_pr_user` rejects it with `"Pull requests need a project room"`. This keeps `environment.prs` empty.

A room with no folder at all must not break the storage queries. With `LEFT JOIN`, `COALESCE(r.folder, p.folder)` can be `NULL` (for example `Hub::create_room(.., None, ..)`), and decoding it as `String` fails with `InvalidColumnType`. `room_storage_folder`, `RoomUploads::of_room`, `attachment_references`, and `work_folders` filter `COALESCE(r.folder, p.folder) IS NOT NULL` or decode `Option<String>`. One such attachment row would otherwise break `delete_unsent_file` and `remove_room_uploads` for every room.

This split guarantees that uploads, image paste/drop, file previews, and `hub_attach` work identically in General rooms, while Canvas, project file browsing, `hub_review_diff`, skill project-document/script imports, and Git/PR watching cleanly reject or skip General rooms.

### Creation and Deletion

#### Creation (`POST /api/rooms`)

`NewRoom` already accepts `folder: Option<String>`.

1. If `folder` is `None` or blank after trimming:
   - If `worktree == true`, return HTTP 400 `"A Git worktree requires a project folder"`.
   - Validate `providers` via `parse_room_providers`.
   - Reserve a unique room code.
   - Create `<general_root>/<code>` on disk before committing the transaction (checking that `<code>` is a safe single segment and creating `general_root` if missing). Room codes can repeat after a deletion, so a code whose directory already exists is skipped: a new room never inherits leftover files.
   - Insert the room with `project_id = NULL`, `folder = Some(<scratch>)`, `worktree = NULL`, `permission_mode = 'auto'`, and insert its members with `folder = <scratch>`.
   - If the transaction fails, remove the newly created `<general_root>/<code>` directory.
2. If `folder` is non-empty, keep existing project/worktree creation unchanged.
3. Adding a provider later (`Hub::launch_labels_agent`) already queries `COALESCE(r.folder, p.folder)` with `LEFT JOIN projects`, so it inherits `rooms.folder` (the room's scratch directory) automatically.
4. A scratch directory deleted by hand while its room exists is recreated where it is needed: `upload_user_file`, `Hub::attach`, `launch_labels_agent`, turn admission, and `begin_answer_run` ([hub/answer.rs](../../crates/hub/src/hub/answer.rs)). One helper in `hub/general.rs` does this while the caller **holds the database lock** (uploads and `hub_attach` also hold `self.files`), after reading that the room row still exists and is a General room whose folder is inside `general_root`. Checking and creating under one lock stops a concurrent call from recreating an orphan directory after `purge_room`.

#### Deletion (`DELETE /api/rooms/{code}`)

1. `purge_room` captures `general_dir: Option<PathBuf>` when `rooms.project_id IS NULL && rooms.worktree IS NULL && rooms.folder IS NOT NULL`.
2. `turn_exits` covers main turns only. A `Send now` answer run ([agents/answer.rs](../../crates/hub/src/agents/answer.rs)) also has its process in the scratch folder: `stop_agent` cancels it, but nothing waits for it. Give `ActiveRun` an exit token that `AnswerSlot::drop` cancels, and have `purge_room` add the room's tokens to `PurgedRoom.exits` while it still holds the connection (lock order: connection, then `answer_runs`).
3. After committing the database deletion and waiting for those exits (`wait_for_turn_exits`), `delete_room` removes `general_dir` only when:
   - `stopped == true` (all turns and answer runs have exited),
   - `general_dir` is a direct child of canonical `general_root` and is not a symlink,
   - no remaining row in `projects` or `rooms` references that path.

   It checks these while holding the `files` lock and the database connection, renames the folder into a new `.deleting-*` folder inside `general_root`, releases both locks, and then removes it. A large folder therefore blocks no other room, and a new folder at the old path is never removed. A Hub that stops during the removal can leave a `.deleting-*` folder behind.
4. Any filesystem error during scratch cleanup, or a run that did not exit in time, is logged and does not fail room deletion. The leftover directory is never reused (see Creation).
5. For `delete_unsent_file` and `attachment_references`, change the `JOIN projects p` to `LEFT JOIN projects p` so unsent uploads in a General room are still cleaned up when the user removes a chip before sending.

### Turn Access, Permissions, and External MCP

General rooms use the same permission modes as project rooms.

- **Auto (default):** chat turns start read-only and `hub_request_write` reruns the request as a write turn, with the scratch folder as `cwd`. Actions outside it follow each provider's existing flow. Approvals are one-time only, because there is no `project_id` (C10).

  | Provider | Write turn in `Auto`, action outside the scratch folder |
  | --- | --- |
  | Claude | A one-time Strix card for edits outside `cwd` and for shell and web tools. |
  | Codex | Codex's own reviewer decides (`auto_review`). No Strix card appears. |
  | Antigravity | An action that has to leave agy's sandbox ends the turn as `BLOCKED`. `hub_run_command` is offered on Windows and macOS only, so on Linux this needs Full access. |

- **Full access:** allowed. The user turns it on through the same `PermissionModeMenu` and confirmation as in a project room, and it lasts until revoked or Strix restarts. `grant_full_access` and `eligible_writers` are unchanged.
- **Cross-room write risk:** a General room writer is not serialized against project rooms, because `git::working_tree(&scratch)` is `None` (C8). With write access outside the scratch folder it can edit a repository that another room is working on. With Full access this happens without approval.
- **Writer lock:** same-room serialization (`should_defer_code_turn`) still applies. Two General rooms never wait for each other.
- **Approval cards:** a General room has no rule cards, because neither of their approvals can be saved (C10).
  - `request_permission` rejects a General room with `"This general chat cannot open permission cards. Stop the blocked operation and tell the user; they can enable Full access."`, and `add_requests_in` creates no card for one (turn-result denials are only logged).
  - A Claude prompt in a Full access turn, which opens a rule card in a project room, opens a live provider-approval card (`Allow once` / `Deny`) instead; the eligibility check in `ask_provider_approval` accepts that case.
  - Live cards in `Auto` work unchanged. `permission_hint` omits the `hub_permission_request` instructions for General rooms.
- **External MCP servers:** General rooms get **shared** servers only (`server.shared`, which run in the home directory). In `mcp_servers/gate.rs`, apply one availability check in all three places: `list_gated_tools`, `offered()` (which re-reads the settings after listing), and `admit_mcp_call`, which rejects a per-project server with `"Per-project MCP servers require a project folder."`. `load_job_row` / `agent_job_from_db` in [agents/jobs.rs](../../crates/hub/src/agents/jobs.rs) also computes `AgentJob.mcp_tools` with `enabled = 1` alone; for General rooms it adds `shared = 1`, so prompts do not advertise tools that cannot be used.
- **Skills:** reading enabled skills (`hub_skill`, `hub_skill_document`), proposing a skill without `documents` (`hub_skill_propose`), and editing an existing skill (`hub_skill_edit`) all work. Adding a script from a project file (`hub_skill_script_add`) and attaching project documents reject through `room_project_folder`. Running a skill script (`hub_skill_run`) runs in the scratch folder with one-time approval only and never saves a project trust.

### Prompts and Briefing

Add `is_general: bool` to `AgentJob` (the General room definition above, loaded in `load_job_row`).

- **[agents/prompts.rs](../../crates/hub/src/agents/prompts.rs):** When `job.is_general` is true, replace `"The project folder is your current working directory."` with:
  `"This is a general chat with no project repository. Your current working directory is a scratch folder for this room. You may work on other files on this computer when the user asks and this turn's permission allows it."`
  Step 2 of the same prompt says `"run commands in the project folder as needed"`; for General rooms it says `"run commands in your working folder as needed"`.
- **[hub/answer.rs](../../crates/hub/src/hub/answer.rs):** `answer_prompt` (the `Send now` run, K5) says `"Answer from what you can read in the project folder"`; for General rooms it names the room's scratch folder.
- **[agents/providers/mod.rs](../../crates/hub/src/agents/providers/mod.rs):** In `permission_hint`, when `job.is_general` is true, omit `"Use hub_review_diff for Git and pull request diffs."`.
- **[hub/briefing.rs](../../crates/hub/src/hub/briefing.rs):**
  - Skip `design_kit_section` when `room_project_folder` returns `None`, instead of writing its current "no project folder" line, so Design-labeled agents are not asked about `.strix/canvas/_kit/`.
  - In `append_running_turns` ([hub/answer.rs](../../crates/hub/src/hub/answer.rs)), `r.project_id = (SELECT project_id FROM rooms WHERE id = ?1)` evaluates to `UNKNOWN` when `project_id IS NULL`, so only teammates in the same General room are listed (verified safe; add a regression test).

### Room Defaults (`GET /api/room-defaults`)

`Hub::room_defaults` copies the team and labels from the latest room of any kind (C14). Project and General rooms get separate defaults, so opening a one-agent General chat does not change the team of the next project room:

| Request | Source room |
| --- | --- |
| `GET /api/room-defaults` | Latest room with `project_id IS NOT NULL` |
| `GET /api/room-defaults?scope=general` | Latest General room |

With no source room, both use `starting_default`, as today.

### Frontend UI

- **New Room (`Lobby.tsx`, `FolderPicker.tsx`, `newRoomDraft.ts`, `openRoom.ts`):**
  - Change `NewRoomDraft` so the target is explicit:
    `target: { kind: "default" } | { kind: "general" } | { kind: "folder"; path: string }`
    This prevents choosing **General** from falling back to `recentFolders()[0]`.
  - Add a **General chat (no folder)** item at the top of `FolderPicker` (above recent folders, with a divider). When selected, the chip displays **General** (with a chat/globe icon instead of a folder icon).
  - When `target.kind === "general"`:
    - Hide `WorktreeSwitch` and disable `folderWorktree` polling (`worktree = false`).
    - Keep `PermissionModeMenu` with **Full access** available. Its confirmation names **General chat** instead of a folder and says the writers can reach files anywhere on this computer. `useFullAccessGrant` keys the grant on the target kind and folder, so switching between **General** and any other target drops the confirmation.
    - Load team defaults with `scope=general`: `roomsApi.roomDefaults` takes the scope, and `useRoomTeam` ([useRoomTeam.ts](../../src/components/workspace/lobby/useRoomTeam.ts)) accepts it and uses the query key `["roomDefaults", scope]`.
    - The `!cleanFolder` guard in `Lobby.open()` must not block a General target.
    - `openRoom` calls `hub.createLabelsRoom(null, team, false)` (`POST /api/rooms` with `folder: null`) and does not call `rememberFolder`.
    - Include the target kind in `PendingRoom` retry comparison so switching between a folder and General discards an unopened pending room cleanly.
  - Add `general?: boolean` to the lobby member of the `View` union in [App.tsx](../../src/App.tsx), and extend `Lobby`'s `request` prop to accept `{ general: true }` so the sidebar's General group **New room** shortcut opens Lobby pre-selected to **General**.
- **Sidebar (`Nav.tsx`):**
  - Group rooms where `room.project_id == null` under **General** (instead of `"No folder"`). The group stays at the **bottom**, where `"No folder"` sorts today. A legacy room with no project and no folder lists there too and behaves as today.
  - Add a `+` (**New general room**) button on the General group header (no Rename, Change folder, or Delete project actions). Groups are built from rooms, so the header and its button appear once a General room exists; New Room creates the first one.
- **Room Header & Side Panels (`Room.tsx`, `RoomHeader.tsx`, `RoomInfoPanel.tsx`):**
  - Breadcrumb renders `General / <room title>`.
  - Hide the **Canvas** and **Room info** buttons and close both panels when a General room is opened.
  - In `Room.tsx`, pass `null` as the `OpenCanvasContext` value to `RoomChat` and `RoomPreview` when `info.general` is true. An opener with `folder: null` is not enough: `canvasRefFromPath` ([CanvasLink.tsx](../../src/components/workspace/markdown/CanvasLink.tsx)) still matches relative `.strix/canvas/...` paths.
  - Nothing a General room needs lives only in Room info. Permission mode and **Revoke Full access** stay in `PermissionModeMenu` in the composer ([Composer.tsx](../../src/components/workspace/chat/Composer.tsx)), one-time approval cards stay in the chat, and the agent list stays in the header's provider menu, where **Add** works without a project folder ([AddProviderItem.tsx](../../src/components/inspector/AddProviderItem.tsx)). Environment and Changes need a project folder, and a General room has no saved rules.
- **Composer (`RoomChat.tsx`, `Composer.tsx`, `useAttachments.ts`):**
  - Keep `hasFolder = false` so `@file` suggestions stay off, and pass the room's `general` flag as well.
  - `useAttachments.addFiles` must accept upload, paste, and drop when `general` is true (today it rejects them, C17).
  - Hide `From project folder` and its folder hint in General rooms.

## Changes

| Rule | Becomes | Depends on the old rule |
| --- | --- | --- |
| C1 | `POST /api/rooms` accepts `folder: null` or blank when `worktree` is false and creates a General room in `<general_root>/<code>`. Blank `folder` with `worktree: true` is rejected. | Tests expecting `create_labels_room("", ...)` to fail (`create_labels_room_reports_the_first_problem_and_writes_nothing` in [hub/tests.rs](../../crates/hub/src/hub/tests.rs)). |
| C2 | `launch_labels_agent` uses `COALESCE(r.folder, p.folder)`, which is the scratch folder for General rooms, recreating it if missing. | None; only rooms with neither `rooms.folder` nor `projects.folder` fail. |
| C4 | `RoomInfo.work_folder` is `CASE WHEN r.worktree IS NOT NULL THEN r.folder END`; `RoomInfo.general` reports whether the room is a General room. | [RoomHeader.tsx](../../src/components/workspace/room/RoomHeader.tsx), [Nav.tsx](../../src/components/navigator/Nav.tsx), [Room.tsx](../../src/components/workspace/Room.tsx). |
| C5, C6 | `room_storage_folder` (`LEFT JOIN`, `NULL` safe) serves attachments and `work_folders`; `room_project_folder` (`INNER JOIN`) serves Canvas (including an explicit refusal in `canvas_comment`), project files, `hub_review_diff`, skill project files, Design kit, and project watch. PR linking skips General rooms. | All 10 callers of `Hub::room_folder`, plus `room_folder_in`, `RoomUploads::of_room`, `attachment_references`, `link_prs_from_text`, and `link_pr_user`. |
| C11 | Unchanged: General rooms can grant Full access. The New Room confirmation names General chat instead of a folder. | [PermissionModeMenu.tsx](../../src/components/workspace/PermissionModeMenu.tsx), [useFullAccessGrant.ts](../../src/components/workspace/lobby/useFullAccessGrant.ts). |
| C12 | General rooms list, are advertised, and may call only shared MCP servers. | `list_gated_tools`, `offered`, `admit_mcp_call`, `AgentJob.mcp_tools`. |
| C10 | General rooms open live approval cards only, never rule cards. | `request_permission`, `add_requests_in`, `ask_provider_approval`, `claude_permission`, `permission_hint`. |
| C13 | Prompts and briefings adapt wording for General rooms and skip `design_kit_section`. | [agents/prompts.rs](../../crates/hub/src/agents/prompts.rs), [agents/providers/mod.rs](../../crates/hub/src/agents/providers/mod.rs), [hub/briefing.rs](../../crates/hub/src/hub/briefing.rs). |
| C14 | `room_defaults` separates project-room defaults from General-room defaults. | [Lobby.tsx](../../src/components/workspace/Lobby.tsx), `room_defaults` tests in [hub/tests.rs](../../crates/hub/src/hub/tests.rs). |
| C15–C17 | New Room offers **General** in `FolderPicker`; the sidebar shows **General** at the bottom with a new-room shortcut; the Room header shows `General / <title>` and hides the Canvas and Room info buttons; the composer accepts uploads. | [Lobby.tsx](../../src/components/workspace/Lobby.tsx), [FolderPicker.tsx](../../src/components/workspace/lobby/FolderPicker.tsx), [newRoomDraft.ts](../../src/components/workspace/lobby/newRoomDraft.ts), [openRoom.ts](../../src/components/workspace/lobby/openRoom.ts), [Nav.tsx](../../src/components/navigator/Nav.tsx), [RoomHeader.tsx](../../src/components/workspace/room/RoomHeader.tsx), [Composer.tsx](../../src/components/workspace/chat/Composer.tsx), [useAttachments.ts](../../src/components/workspace/chat/useAttachments.ts). |
| C18 | `delete_room` removes `<general_root>/<code>` after all turns exit. | `purge_room` and `delete_room` in [hub/rooms.rs](../../crates/hub/src/hub/rooms.rs). |

## Writers of the Affected State

| State | Writers | Change |
| --- | --- | --- |
| `rooms` (`project_id`, `folder`, `worktree`) | `Hub::create_labels_room` ([hub/labels.rs](../../crates/hub/src/hub/labels.rs)), `Hub::create_worktree_room` ([hub/worktree.rs](../../crates/hub/src/hub/worktree.rs)), test helper `Hub::create_room` ([hub/rooms.rs](../../crates/hub/src/hub/rooms.rs)), `Hub::purge_room` ([hub/rooms.rs](../../crates/hub/src/hub/rooms.rs)) | `create_labels_room` inserts `project_id = NULL, folder = <scratch>` for General rooms; `purge_room` returns `general_dir` for post-exit cleanup. |
| `members.folder` | `insert_room_provider` ([hub/labels.rs](../../crates/hub/src/hub/labels.rs)), `launch_labels_agent` ([agents/jobs.rs](../../crates/hub/src/agents/jobs.rs)), `move_project_agents` ([agents/session.rs](../../crates/hub/src/agents/session.rs)) | `insert_room_provider` and `launch_labels_agent` store the scratch path. `move_project_agents` filters `WHERE r.project_id = ?1`, so General rooms are untouched. |
| `<general_root>/<code>` on disk | New general-room helper (create on room creation, recreate under the database lock, remove in `delete_room`) | Single owner module (`hub/general.rs`) validates path containment inside `general_root` before creating or deleting. |
| `full_access_grants` | `Hub::grant_full_access`, `Hub::revoke_room_full_access` ([permissions/full_access.rs](../../crates/hub/src/permissions/full_access.rs)) | Unchanged. |
| `NewRoomDraft` / `pendingRoom` | [newRoomDraft.ts](../../src/components/workspace/lobby/newRoomDraft.ts), [Lobby.tsx](../../src/components/workspace/Lobby.tsx), [openRoom.ts](../../src/components/workspace/lobby/openRoom.ts) | Explicit `target` union distinguishes default, folder, and general. |
| `room_prs` | `Hub::link_pr`, through `link_prs_from_text` and `link_pr_user` ([projects/watch.rs](../../crates/hub/src/projects/watch.rs)) | Both skip or reject General rooms. |
| `permission_requests` | `add_requests_in`, `ask_provider_approval` ([permissions/requests.rs](../../crates/hub/src/permissions/requests.rs), [permissions/live.rs](../../crates/hub/src/permissions/live.rs)) | No rule cards for General rooms. |
| Schema | [db/schema.sql](../../db/schema.sql) | No change. |

## Cases

Every event source from [Writing Specs](../playbooks/workflows/writing-specs.md#events-to-check) is covered below.

| ID | Event | State before | Result | Test |
| --- | --- | --- | --- | --- |
| K1 | User creates General room (`folder: null`, `worktree: false`) | Valid providers, no folder chosen | Creates `<general_root>/<code>`, inserts room with `project_id = NULL`, `work_folder = null`, `general = true`, members' `folder = <scratch>` | `create_general_room_creates_scratch_and_sets_room_info` |
| K2 | User requests `folder: null` with `worktree: true` | Any | Rejected (HTTP 400 `"A Git worktree requires a project folder"`); nothing written to DB or disk | `create_general_room_rejects_worktree` |
| K3 | DB transaction fails after scratch dir creation | Scratch dir created on disk | Scratch dir `<general_root>/<code>` is removed before returning error | `create_general_room_cleans_up_scratch_on_failure` |
| K4 | User sends chat message in General room | Lock free | Read-first turn starts in `<scratch>` with General prompt (no project folder claim, no `hub_review_diff`, no Design kit) | `general_room_chat_turn_uses_general_prompt_and_scratch_cwd` |
| K5 | User sends message during a running turn in General room | Turn running in General room | Queued in inbox as usual; `Send now` answer run runs read-only in `<scratch>` and `append_running_turns` lists only teammates of this room | `general_room_answer_run_lists_only_same_room_members` |
| K6 | User runs Resume, Restart, Retry, Mark done, or Cancel on a General room member/task | Active or stopped member/task | Behaves identically to project rooms using `<scratch>` as `cwd` | `general_room_member_lifecycle_and_task_actions` |
| K7 | User uploads file/image, previews it, or removes unsent upload in General room | Open General room | Saved under `<scratch>/.strix/files/`, served by `attachment_content`, removed on `delete_unsent_file` | `general_room_uploads_preview_and_unsent_delete` |
| K8 | Agent calls `hub_attach` in General room | Active turn in General room | Copies/links file inside `<scratch>/.strix/files/` and posts attachment message | `general_room_agent_attach_works_in_scratch` |
| K9 | Client or agent calls Canvas, `canvas_comment`, `project-files`, `link_project_file`, `hub_review_diff`, `hub_skill_script_add`, or `hub_skill_propose` with `documents` in General room | Open General room | `canvas` returns empty pages; every other call rejects for lack of a project folder; nothing is posted or written | `general_room_rejects_project_only_operations` |
| K10 | Member added, removed, or labels changed in General room | Open General room | `launch_labels_agent` assigns `<scratch>` as `members.folder`; removal and label changes behave as today | `general_room_add_remove_and_relabel_member` |
| K11 | User enables Full access in General room | Open General room with an eligible writer | `grant_full_access` succeeds, the writer's next turn runs with Full access, and Revoke stops it as in project rooms | `general_room_allows_full_access` |
| K12 | Agent needs approval in General room | Running turn | A live card offers `Allow once` / `Deny` (never `Always`) and expires as today. `hub_permission_request` is rejected and turn-result denials open no card | `general_room_permission_live_cards_only` |
| K13 | Provider hits usage limit (with or without reset time) in General room | Multi-provider General room | Master handoff and quota wait behave identically to project rooms | `general_room_master_handoff_on_quota` |
| K14 | Agent lists or calls external MCP tools in General room, or a server's `shared` setting changes between listing and call | Shared and per-project servers enabled, or per-project only | Only shared servers are listed and callable; with per-project only, the prompt advertises no external tools | `general_room_mcp_exposes_only_shared_servers` |
| K15 | Turn ends (success, failure, stop, timeout) or finishes late after room deleted | Running turn in General room | Normal settlement; late finish writes nothing and cannot recreate deleted scratch dir | `general_room_late_turn_after_delete_leaves_no_scratch` |
| K16 | Room deleted while a turn is running in General room | Active turn + uploaded files in `<scratch>` | `purge_room` deletes DB rows and cancels turn; `delete_room` waits for exit, then removes `<general_root>/<code>` completely | `delete_general_room_stops_turns_and_removes_scratch` |
| K17 | Two General rooms run write turns concurrently, or alongside a project room | Project room holds Git working-tree lock | Neither General room waits for the project room or for the other General room; only same-room writes serialize | `general_rooms_do_not_share_writer_lock` |
| K18 | Hub restarts mid-turn, has no free turn slot, or hits low memory | General room with queued or running turn | Standard recovery, slot queuing, and low-memory pause; scratch dir preserved across restart | `general_room_survives_hub_restart` |
| K19 | Scratch directory was deleted manually while the room exists; or an upload or answer run races `DELETE` | General room, `<scratch>` missing | Recreated under the database lock on upload, `hub_attach`, `launch_labels_agent`, turn admission, or answer run; after the room row is gone nothing recreates it | `general_room_recreates_missing_scratch_dir`, `general_room_never_recreates_scratch_after_delete` |
| K20 | New Room upload fails for General room, then user switches to a project folder (or vice versa) and retries | `pendingRoom` holds unopened General room | Unopened General room is deleted (including its scratch dir) and a new project room is created | `lobby_switch_between_general_and_folder_discards_pending_room` (frontend unit test) |
| K21 | User attaches, pastes, or drops a file in the General room composer | Open General room (`hasFolder = false`, `general = true`) | The file uploads; `From project folder` is not shown | `general_room_composer_accepts_uploads` (frontend unit test) |
| K22 | User confirms Full access for a new General room, then changes the target | Confirmation held in New Room | Confirmation names General chat; changing the target returns to `Auto` with the reset notice | `lobby_general_full_access_confirmation_resets_on_target_change` (frontend unit test) |
| K23 | Agent runs `hub_skill_run` in General room | Write turn, script approved once | The script runs in `<scratch>`; `general_root_for(data_dir)` is outside `data_dir` | `general_room_runs_skill_script`, `general_root_is_outside_the_data_dir` |
| K24 | Legacy room with no project and no folder has attachment rows | Any room deletes an unsent upload or is deleted | No decode error; other rooms' uploads are cleaned up as today | `folderless_room_attachments_do_not_break_cleanup` |
| K25 | A message or reply in General room contains a PR URL, or the user links a PR | Open General room | No `room_prs` row and no Git refresh; the user link is rejected | `general_room_links_no_pull_requests` |
| K26 | Room deleted while a `Send now` answer run is active | Answer run process in `<scratch>` | `delete_room` waits for the run to exit before removing the directory | `delete_general_room_waits_for_answer_runs` |

*Crossed-out event:* Project rename/move/delete — cannot affect a General room because `rooms.project_id` is `NULL` (verified in [hub/projects.rs](../../crates/hub/src/hub/projects.rs) and [agents/session.rs](../../crates/hub/src/agents/session.rs)).

## Invariants

| ID | Invariant | Test |
| --- | --- | --- |
| I1 | Every General room has `project_id IS NULL`, `worktree IS NULL`, `rooms.folder = <general_root>/<code>`, and `RoomInfo.work_folder == None`, `RoomInfo.folder == None`, `RoomInfo.general == true`. | `create_general_room_creates_scratch_and_sets_room_info` |
| I2 | `room_project_folder` returns `None` for every General room; `room_storage_folder` returns `Some(<general_root>/<code>)`. | `general_room_storage_and_project_folder_split` |
| I3 | `Hub::active_rooms` never includes a General room, so `watch_loop` never runs Git, PR, or Canvas checks on `<general_root>/<code>`. | `active_rooms_excludes_general_rooms` |
| I4 | Full access behaves in a General room as in a project room: it needs an eligible writer in an open room, starts only after the user confirms it, and ends on revoke, restart, or when no eligible writer is left. | `general_room_allows_full_access` |
| I5 | Deleting a General room removes `<general_root>/<code>` only after its turns and answer runs exit, never deletes anything outside `general_root` or through a symlink, and nothing recreates it afterwards. | `delete_general_room_stops_turns_and_removes_scratch`, `delete_general_room_waits_for_answer_runs`, `delete_general_room_refuses_path_outside_general_root`, `general_room_never_recreates_scratch_after_delete` |
| I6 | A General room never blocks or is blocked by another room's writer lock. | `general_rooms_do_not_share_writer_lock` |
| I7 | No General room writes a row into `projects`, `permission_rules` (`scope = 'always'`), or `skill_script_trusts`. | `general_room_writes_no_project_scoped_rows` |
| I8 | Creating or deleting a project never deletes, renames, or moves a General room or its agents. | `project_actions_do_not_affect_general_rooms` |
| I9 | Selecting **General** in New Room never falls back to `recentFolders()[0]` and never adds an internal path to `strix.recentFolders`. | `lobby_general_selection_never_falls_back_to_recent_folder` |

## Open Questions

All four are answered (room message #2078).

| Question | Recommendation | Decides | Answer |
| --- | --- | --- | --- |
| **Q1. Write & web access in General rooms:** read-first + `hub_request_write` in `Auto`, or strictly read-only forever? | Read-first + `Auto` in the scratch folder. | `request_write`, `label_turn_access`, `grant_full_access`, `hub_skill_run` (K4, K8, K11). | **Write and operate on the user's computer.** Same permission modes as project rooms: `Auto` by default, and Full access allowed when the user turns it on. |
| **Q2. External MCP servers in General rooms:** shared servers only, or none? | Shared MCP servers only. | `mcp_servers/gate.rs` and `AgentJob.mcp_tools` (K14). | **Agreed:** shared servers only. |
| **Q3. Sidebar placement & room defaults:** General group at the top or bottom, and separate team defaults? | Top of the sidebar and separate defaults. | `Nav.tsx` sorting, `Hub::room_defaults`, `Lobby.tsx` team resolution. | **Bottom of the sidebar**, with a `+` button. Team and label defaults stay separate from project rooms. |
| **Q4. Header buttons in General rooms:** hide **Canvas** and **Room info**, or keep a slim panel? | Hide both. | `RoomHeader.tsx` and `Room.tsx` side-panel handling. | **Agreed:** hide both. |

## Implementation Order

After an independent reviewer has checked this spec:

1. **Hub storage & room folder split:** Add `general_root` to `Hub`, `hub/general.rs`, and split `room_storage_folder` vs `room_project_folder` across all callers. Update `RoomInfo` (`work_folder`, `general`), `create_labels_room`, `launch_labels_agent`, `purge_room`/`delete_room` (including answer run exits), `canvas_comment`, PR linking, and `environment`.
2. **Approvals, MCP, prompts, and defaults:** Keep rule cards out of General rooms, apply the shared-only MCP rule, update prompts and briefing, split room defaults, and cover Full access with a test.
3. **Frontend UI:** Update `RoomInfo` and `roomsApi.createLabelsRoom`/`roomDefaults` types, `App.tsx`, `newRoomDraft.ts`, `openRoom.ts`, `useRoomTeam.ts`, `useFullAccessGrant.ts`, `FolderPicker.tsx`, `Lobby.tsx`, `Nav.tsx`, `RoomHeader.tsx`, `Room.tsx`, `RoomChat.tsx`, `RoomPreview.tsx`, `Composer.tsx`, `useAttachments.ts`, and `PermissionModeMenu.tsx`.
4. **Tests & docs:** Add all Rust tests (`K1`–`K19`, `K23`–`K26`, `I1`–`I8`) and frontend tests (`K20`–`K22`, `I9`), then update [Rooms and Chat](../domain/rooms-and-chat.md) and [Design Decisions](decisions.md).
