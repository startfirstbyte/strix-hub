---
type: Design
title: Design Decisions
description: Product and architecture decisions and their implementation status.
tags: [architecture, design, decisions]
status: stable
sources:
  - id: original-spec
    resource: https://claude.ai/artifact/DpHViNDZdfy2mimK9utRQr
    title: Original product specification
  - id: original-ui
    resource: https://claude.ai/artifact/1j5FGQ8wwK37bfSwaEZhQH
    title: Original UI design
---

# Design Decisions

This record summarizes the [original specification](https://claude.ai/artifact/DpHViNDZdfy2mimK9utRQr)[^original-spec], the [UI design](https://claude.ai/artifact/1j5FGQ8wwK37bfSwaEZhQH)[^original-ui], and later decisions. This record takes precedence where those sources differ.

[^original-spec]: Original product specification.
[^original-ui]: Original UI design.

**Implemented** means the code exists in `crates/hub`, `src`, or `src-tauri`. **Partial** lists the missing parts. **Removed** marks a decision that is no longer active.

## Find a Decision

- Product scope and UI choices. [Product](#product) · [Desktop app](#desktop-app).
- Agent connections, sessions, and recovery. [Connections](#connections) · [CLI sign-in](#cli-sign-in) · [Disconnected members](#disconnected-members) · [Host resources](#host-resources).
- Room setup, assignments, and approvals. [Rooms, roles, and permissions](#rooms-roles-and-permissions).
- Chat, context, and agent replies. [Messages and token budget](#messages-and-token-budget) · [Context and storage](#context-and-storage) · [Secretary and Memo](#secretary-and-memo) · [Master and chat replies](#master-and-chat-replies).
- Files and project state. [Attachments](#attachments) · [Design canvas](#design-canvas) · [Git branches and pull requests](#git-branches-and-pull-requests).
- Work still outstanding. [Remaining limits](#remaining-limits).

## Product

| Decision | Status |
|---|---|
| Run locally and prioritize Windows. macOS comes later. | |
| Product name **Strix**, after the owl genus and the name for a group of owls, a parliament. Previously Agent Hub. The command and MCP server are both named `strix`. Data lives in `%LOCALAPPDATA%\Strix`, with `.strix/` in each project. First startup migrates the old `AgentHub` data directory. | Implemented |
| The user creates rooms, assigns work, and approves requests. Claude Code and Antigravity agents are room members. Claude Desktop is unsupported. | Implemented |
| Rooms have no membership limit. | Implemented |
| Minimal styling with Morning Mist and Night Mist palettes, Be Vietnam Pro for text, and JetBrains Mono for code. | Implemented |
| The UI, Hub messages, and built-in agent instructions use English. Agents answer users in the user's language. The Hub refreshes unedited stock instructions when opening a database and recognizes legacy system notices in saved history. | Implemented |
| Prefer icon buttons. Member counts appear as small text alongside room names, such as “4 agents”. | Implemented |

## Desktop App

| Decision | Status |
|---|---|
| On Windows and macOS, standard Antigravity Auto writers can request live approval for a command run by the Hub with PowerShell or POSIX sh, respectively. The user reviews the shell, script, and project directory. One-time approval is bound to the active turn. | Windows verified with a live provider. macOS live provider verification pending. |
| The sidebar room menu offers Rename and Delete. Renaming keeps the room code and updates the sidebar and breadcrumb. Deletion requires confirmation because it stops agents and permanently removes room history. Agents keep running if the deletion transaction fails (#153). Deleting the open room returns the user to the lobby. Project files and canvas designs stay in place. Only unchanged user uploads exclusive to the deleted room are eligible for cleanup. | Approved (#144) |
| The Tauri app uses the `api` command for local HTTP because the Hub rejects `Origin`. The UI polls room data, while Connections receives `login-event`. See the [Hub and desktop flow](../architecture/technical-spec.md#1-overview). | Implemented |
| Strix-launched agents run one process per turn to release resources between turns. See the [lifecycle and adapters](../architecture/technical-spec.md#6-agents-launched-by-strix-agents). | Implemented |
| The chat composer saves one permission mode for a room (`Auto` or session-scoped `Full access`) and shows provider limitations. The room's pending save survives navigation. Agents read the confirmed mode at turn admission. Plan room mode was removed (`024_remove_plan_mode.sql` migrates existing Plan rooms to Auto and releases deferred wakes, `SCHEMA_VERSION = 24`). | Implemented (#107, #191) |
| Changing permission mode retires unused one-time grants in that room. In Manual and Accept edits, Strix directs eligible Codex writers to the native approval flow. | Implemented (#107) |
| Full access requires confirmation for a specific writer and provider session. The grant lives in Hub memory and falls back to the stored room mode when cleared. Enabling it needs the desktop app's in-memory key, and agents get a token that only opens `/mcp`, because a confirmation flag alone proves nothing about who sent it. Manual and Accept edits remain readable for existing rooms. | Partial (#191). The Hub tracks grants and revocation. The composer confirms or revokes the grant and each adapter selects its native mode. Effective provider and OS policy requires live verification. |
| Antigravity gets models from `agy models` and reloads the list on refresh. Effort levels are Low, Med, High, XHigh, and Max. | Implemented |
| Strix adds the `strix` server with `"disabled": false` to `~/.gemini/config/mcp_config.json` and adds `mcp(strix/*)` to `permissions.allow` in `~/.gemini/antigravity-cli/settings.json`. It saves a `.strix-bak` copy on first change. Files with comments are reported and left intact because they are not plain JSON. | Implemented |
| Strix switched from Gemini CLI to Antigravity (`agy`). Existing data and the `gemini` / `gemini_cli` aliases still load. On the next turn the Hub changes the provider to `antigravity` and clears the old session ID and model. | Implemented |
| After each turn, preexisting messages count as delivered even if the agent did not read them, so the Hub avoids repeating the turn. `labels` rooms expose Resume, Restart, and Remove through `ProvidersMenuPopover`. | Implemented (#137) |
| A member invited to a `roles` room without a role used the `JoinRole` popup. `labels` rooms manage members by provider through the header `Providers` dropdown (`ProvidersMenuPopover`) and `+ Provider` (`AddProviderPopover`). | Implemented (#83, #137). `JoinRole`, invitations, and `ProvidersDialog` were removed. |
| Roles allows users to view and edit role instructions and add roles for `roles` rooms. Agents receive updates on their next turn. | Implemented |
| Build NSIS and MSI Windows installers with `npm run tauri build` on Windows. | Configured |

## Connections

| Decision | Status |
|---|---|
| Strix uses MCP Streamable HTTP (rmcp) for agents and a local HTTP API for the UI. See [protocol and authentication](../architecture/technical-spec.md#4-mcp-protocol-mcp). | Implemented |
| The Hub provisions MCP configuration with a token. | Implemented (#27). The Hub provisions Antigravity. The app removed Add to Claude Code and the Commands/Connections setup snippets for Claude (#82). Issue #83 removed `strix setup` alongside self-launched sessions. |
| CLI sign-in uses the Connections panel and the PTY flow documented below. | Implemented (#68, #69, #81, #82) |
| Remove Claude Desktop support and the `strix-mcp.exe` stdio bridge. | Implemented |
| The Hub identifies an agent by the `member_key` Strix assigned at launch (#83). See the [MCP contract](../architecture/technical-spec.md#4-mcp-protocol-mcp). | Implemented |
| Rejoining used to call `hub_join` with the previous `member_key` to preserve the role and unread messages. | Removed (#83). Strix-launched agents use Resume. |
| Issue #83 removed self-launched invite sessions, including `hub_join`, `hub_wait`, `/r/{code}`, UI and room invites, replacement links (`?thay=`), rejoin messages, `JoinRole`, and `strix setup`. The disconnect loop became `cleanup_loop` for old data. `strix room new` prints only room information. | Implemented (#83) |
| Existing `roles` rooms add agents through **Add agent** with a role. | Implemented (#83) |
| Remove `strix setup` and `connect_snippets`. Strix supplies per-turn MCP configuration to launched agents. | Implemented (#83) |
| Migration `017_drop_window_members.sql` marks legacy members with `launched_by_hub = 0` as `removed`. It clears a departed writer, transfers Master to the first remaining Strix-launched member where applicable, and deletes undelivered inbox rows and pending replacement tokens (`SCHEMA_VERSION = 17`). | Implemented (#83) |

### CLI Sign-in

**Sign in**, **Reconnect**, and **Cancel** in Connections run the provider CLI inside a pseudo-terminal through `portable-pty` (ConPTY on Windows). Tauri exposes `start_login`, `send_login_input`, and `cancel_login` directly. Its `login-event` includes the UI-generated `session`, so the UI can discard events from old sessions. The app extracts an OAuth URL from an OSC 8 hyperlink or a complete URL in the output and opens it through opener.

Cancel clears the current attempt, including one still starting. When a canceled or superseded attempt later returns a PTY session, Tauri cancels that session. Completion from an older attempt leaves the current attempt active.

Claude uses `claude auth login`. This avoids the TUI, repeated home-folder trust prompts, and typing `/login`. That command signs into a Claude subscription. ConPTY cursor advances (`CSI n C`) become spaces, and prompt markers are compared after stripping whitespace. Antigravity uses `agy acp --login` with `SSH_CONNECTION=1` to avoid the TUI and a second browser tab. Recheck that undocumented behavior when upgrading `agy`. Codex uses `codex login`.

When the CLI asks for an authorization code or callback URL, `login.rs` emits `needs_code`. Claude's code is optional because its localhost callback often completes the flow. Antigravity requires a code, and Codex does not show a code field. `needs_code` and `needs_input` inspect output since the user's latest input and reappear if the CLI asks again, such as after an invalid code. The details panel opens for an unfamiliar prompt or when the user chooses **Show details**. Launch arguments, environment, automatic input, and silent-CLI terminal behavior are in `LoginSpec`.

Claude sign-in also polls `claude auth status --json` every three seconds. It captures the baseline before launch. Tauri runs `start_login` on a blocking thread and cancels a session created after the user has already pressed Cancel. Sign-in finishes when `loggedIn` becomes true. Reconnect finishes when `loginExpiresAt` differs from the first reading after login started, so an early automatic refresh does not mislead the check. When the baseline cannot be read, the flow falls back to CLI output.

`GET /providers` returns `logged_in` and `login_expires_at`. Claude reads `claude auth status`, Codex reads `codex login status`, and Antigravity infers the result from `agy models`: a model list means `true`, a sign-in prompt means `false`, and other errors mean `null`. Claude and Codex check again on a cache hit. Antigravity refreshes on a probe or after login and may be up to 10 minutes stale. See `agents::auth_status`. After every sign-in attempt, the UI calls `POST /providers/{provider}/refresh`. `ProviderRefresh::Supersede` starts a fresh probe and prevents an older result from overwriting it. The UI briefly shows **Signed in** while waiting, then uses the actual `logged_in` result.

All three providers share the in-row Connections panel with **Signed in**, **Session expired**, **Not signed in**, or **Sign-in status unknown**. Available controls include **Sign in**, **Reconnect**, **Cancel**, **Dismiss**, **Open browser**, and **Copy link**. A waiter closes the master PTY when the child exits, so ConPTY can return EOF. The session expires after 10 minutes. Login processes run outside the `proctree` Job Object.

For background launches on Windows, `cli_shim::resolve()` can bypass npm/pnpm `.cmd` or `.bat` shims to call `node.exe <entry.js>` or a native `.exe`. Unknown shims and errors use the original command. With `RUST_LOG=strix=debug`, the Job Object listener logs `JOB_OBJECT_MSG_NEW_PROCESS` and identifies visible `ConsoleWindowClass` windows before they disappear. Windows testing found that `agy` starts a background updater and briefly shows a `PseudoConsoleWindow`. `GET /providers` therefore caches version and model probes per CLI path for 10 minutes. The **Add agent** refresh and Connections **Check again** use `?refresh=1`. Missing CLIs and failed version checks are excluded from the cache.

<a name="phòng-vai-quyền"></a>
## Rooms, Roles, and Permissions

| Decision | Status |
|---|---|
| **New room** supports folder search, recent folders, and a directory picker. Enter selects the first result, Esc closes the picker. Choose providers, one Master, and labels per provider. `GET /room-defaults` takes defaults from the most recent `labels` room. The room starts in `review` with a temporary `"New room"` name that the first user message replaces. The older `roles` payload remains compatible. | Implemented (#63, #26) |
| `labels` rooms allow one active member per provider (`status != 'removed'`). The single-row 40 px header shows `<folder> / <conversation>`, a centered `+ Provider` popover (`AddProviderPopover`), and a `Providers` dropdown (`ProvidersMenuPopover`) for labels, model, effort, Master, Resume, Restart, and Remove without a separate provider strip. Replace and Invite were removed in #83. The `roles` flow uses `AddAgent` to choose provider, role, model, and effort, with invitation support described by the original design. If Master status changes while Add Agent is open, the dialog keeps the selected role while it remains eligible. | Implemented (#63, #137) |
| The Providers dialog waits for a fresh room snapshot after a successful edit, including when the user leaves and reopens the room. A newer room read can satisfy that wait. If the latest read fails, **Reload room** retries the read. Newly created labels wait behind pending provider edits and are added to the latest accepted label list because the Hub replaces the entire list. | Implemented |
| TanStack Query shares Hub snapshots across views in the desktop window. Reopening a room can reuse its cached messages and continue from the last accepted message ID. After a provider write succeeds, **Reload room** repeats only the read if the snapshot request fails. | Implemented |
| Claude aliases such as sonnet, opus, haiku, and fable refer to current models. Antigravity loads its models through `agy models` with `default` as the default. Refresh reads the CLI again and the list is stored locally. In **Add agent**, catalog updates supply defaults until the user chooses a model or effort. The dialog keeps that choice when the catalog refreshes and loads defaults when the user switches provider. | Implemented |
| A project represents the directory selected when creating a room. The sidebar no longer has a separate add-project-from-folder item. | Implemented |
| The desktop app replaces the native title bar with window controls in the shared 40 px header. The middle window button toggles native fullscreen in a separate Space on macOS (#171) and maximizes or restores on other platforms. Drag empty space or the breadcrumb to move the window and double-click to toggle maximization. Browser previews omit the controls. | Implemented |
| Sidebar (#112): Open rooms appear once in Hub order, pinned first and then by activity within each group. Expanded navigation groups pinned rooms first, followed by collapsible project groups. Rooms without a project appear under No folder. The app starts with room navigation open and Canvas closed. The header toggle slides navigation in or out over 220 ms, or switches immediately when reduced motion is enabled. Open canvas shows the right panel independently. Closing either panel releases its full width. The sidebar can collapse or resize with the pointer or keyboard. The expanded width is saved locally, independently of the chat/canvas divider. | Implemented (#112, #135) |
| The new flow replaces roles with labels (#63). It seeds `Planning`, `Code`, `Design`, `Design review`, `Code review`, and `Testing`, supports custom labels through `GET`/`POST /labels` and `POST /members/{id}/labels`, and stores them in `labels`/`member_labels`. Members can hold multiple labels. `rooms.flow` distinguishes `roles` and `labels`. Existing rooms retain `roles`, the six default roles, and the role library (#25) through `GET`/`POST /roles/library`. | Implemented (#63, #25) |
| A new member in an ongoing `roles` room waits for the user to assign a role. | Implemented |
| Isolated Antigravity sessions retain isolation through Auto until Restart. Schema v22 tracks Codex approval delivery separately from the user decision. | Implemented (#108) |
| Approval cards show proposed edits. Room decision events retain only the first edit header. Codex command cards show the project-relative working directory. | Implemented (#108) |
| Role handoffs use the room workflow mode. Agent turns use the separate permission setting. Existing rooms with no permission selection retain the provider behavior of their workflow mode. | Implemented (#107) |
| Isolated Auto treats prohibited deletions as blocked actions. A denied Claude Manual edit, including a denial reported only in the final result or an incomplete or oversized request, blocks implicit task completion. Isolated Antigravity gets a final reply after 24 actions. | Implemented (#108) |
| Claude Manual cards include the complete edit input so users can review changes before granting one-time approval. Room events retain only the operation and path. Isolated Antigravity uses existing Hub task authorization for delegation and updates. Text writes reject invalid UTF-8 and NUL bytes and create missing directories only after authorization. | Implemented (#107) |
| The composer offers Auto and session-scoped Full access; legacy Manual and Accept edits rooms stay readable until switched to Auto. Manual requires fresh approval for Claude project edits. Codex and isolated Antigravity approvals apply to one action in a live turn. If the approval summary exceeds the review limit, Strix asks for a smaller request. The Hub mediates isolated Antigravity file and command actions because native ACP can skip permission callbacks. An isolated Antigravity refusal or a declined Codex approval blocks implicit task completion and keeps dependent tasks waiting. The Hub preserves the briefing on disconnect and keeps writer and label changes pending across acknowledgement. Isolated workers can retrieve omitted messages and shared text uploads within the turn snapshot. | Implemented with provider limits (#107, #191) |
| Codex writer Auto requests workspace-write App Server turns with sandbox networking disabled and the user as approval reviewer. Strix verifies the reported policy, declines to start if an active configuration layer contains a rule file, and uses one-time cards for eligible native approval requests. Codex CLI discovery on Windows uses the desktop executable, current standalone releases, and PATH; other platforms prefer PATH. | Partial (#191). App Server contract covered by tests. Live enforcement requires provider and OS verification. |
| Claude writer Auto uses restricted mode for unmanaged personal sign-ins on native Windows. It permits ordinary project edits and requires one-time approval for shell and web actions. The adapter retains user and project deny and ask rules for the turn. Read-only members lack shell and web tools. | Partial (#191). Checked Windows Bash approvals against a disposable file. macOS and Linux Auto await verification. |
| Antigravity isolation checks the native CLI, PowerShell, and dedicated sign-in profile before admitting a provider to an isolated mode. Session rollover keeps the agent in the isolated adapter and restores its briefing from room history. Restart cancels pending session setup even when the agent had no previous session ID. | Implemented (#108) |
| `roles` rooms use one writer (`writer_member_id`, Members UI or `strix writer`). In `labels` rooms, Code holders retain write access and an assigned editing task grants its provider access for the execution turn. The room permission mode still applies. `agent_loop` serializes writing turns in the same room. Claude Review uses `hub_permission` to reject unauthorized edits outside `.strix/`. Auto disables Edit, Write, MultiEdit, and NotebookEdit for a read-only Claude agent, including `.strix/`. Antigravity and historical window sessions get write instructions from their prompt or context. Shell writes are not technically blocked by that policy. | Implemented (#17, #63) |
| Other members' chat provides context. In `roles` rooms the Master addresses `@vai`, and in `labels` rooms it assigns work by label. The Master stays within the user's authority. | Implemented in server and turn prompts |
| In `labels` rooms, `hub_tasks` creates `plans` and `tasks` with `task_deps`/`after` dependencies (#63). An explicitly named active provider takes priority. Otherwise the Hub prefers label holders, falling back to active members and preferring a non-Master within each group. Removing a label preserves assignments. It includes the final reply of each direct dependency (about 2,000 tokens per task and 8,000 total), or only the message number when the reply is already in recent messages (#66). The reply is stored in `tasks.result_msg_id` via `018_task_result.sql`. A task completed by `Mark done` or without a final reply passes notes instead. A user chat wake, even alongside a task assignment, requires an explicit `hub_task_update` for completion (#98). A mid-turn `done` delays dependent work and plan reporting until the turn settles. Hub startup releases held tasks. Agents call `hub_task_update` and the Hub settles `done`, `blocked`, `failed`, or `needs_user` at turn end. `messages.task_id` groups messages in the collapsed `TaskBlock`, whose `Retry`, `Mark done`, and `Cancel` use `POST /tasks/{id}`. `plans.reported_at` makes the Hub report plan completion or blockage to the Master once. | Implemented (#63, #66). Desktop verification with real binaries is pending. |
| Phase 1 converts a denied command into a chat card with **Allow once**, **Always allow in this project**, or **Deny**. An approval wakes the agent after its turn. See the [original design](../archive/permissions-design.md). | Implemented |
| The Hub reads Claude's `permission_denials` after each turn and passes one argument per approved rule to `--allowedTools`. Antigravity calls `hub_permission_request`. The Hub edits `permissions.allow` in `~/.gemini/antigravity-cli/settings.json`, preserving `.strix-bak` and avoiding edits to files with comments. One-time rules are removed after the turn and cleaned up on startup. | Implemented. Real-provider verification pending. |
| Dangerous commands such as `rm -rf`, `git push --force`, and `git reset --hard` receive red cards and at most **Allow once**. Antigravity offers only **Deny**. An edited rule may cover at most the originating command. Requests expire after 24 hours. | Implemented |
| `PowerShell` and `Bash` share risk checks. PowerShell can propose `PowerShell(<hai từ đầu>:*)` for suitable commands. Bare rules are allowed for read-only tools and specific MCP tools, while bare PowerShell, Bash, and Edit rules are too broad. Migration v9 revokes existing bare rules and reports them in the room. | Implemented |
| High-risk command families use exact-command rules. Broad wildcards such as `git push:*` or `git:*` and literal wildcards in such commands qualify only for **Allow once**. Migration v10 revokes existing Always rules of that kind and reports them in the room. Antigravity supports command-name rules such as `command(git)`, so its Bash-derived rules are broader. | Implemented for Claude. Limited in Antigravity. |
| Compound detection ignores ordinary quoted delimiters, so `git commit -m "<message>"` can propose `Bash(git commit:*)`. For Antigravity on Unix, backslash-escaped Markdown backticks inside double-quoted Bash arguments support **Allow once** via the displayed command-name grant (#170). Double-quoted substitutions and unterminated quotes still count as compound. Exact-command rules preserve whitespace. | Implemented |
| Safe compound commands split into one rule per segment, each with an editable checkbox in the request card. Redirections such as `2>&1`, `> file`, and `< in` stay with their segment. Segments already covered by project Always rules are omitted. When Bash or PowerShell control flow, interpolation, or grouping makes splitting uncertain, the proposal uses an exact match and allows at most **Allow once**. Multiple rules occupy separate lines in the existing `rule` column. | Implemented. Real-provider verification pending. |
| After-turn rules take effect in the first turn started after approval (P5). The Hub reloads rules immediately before spawning the process. If more cards remain, approval delays the next turn by five seconds (`members.wake_after`) to batch decisions. The last approval wakes immediately. Pending requests group by agent, tool, and rule. A once rule is consumed by the first turn carrying it regardless of whether the command runs. Agents already in a turn are told to finish instead of retrying. If an agent read approval during a turn that lacked the rule, the Hub sends a new wake after turn end. A dangerous request upgrades a grouped card to red. Requests older than 24 hours do not group with new ones or delay a turn. Turn rules are logged. | Implemented |
| Permission notices truncate each rule to 60 characters (P6). A pending card is red if a project Always rule already covers the proposed rule but the command was still blocked. The `already_allowed` flag is computed at listing time. | Implemented |
| When a command cannot form a reusable rule, Claude's waiting `in_turn` request can still allow only that invocation without saving a rule. Dangerous commands and Antigravity still offer only **Deny** in this case. Expiration closes the card and tells the agent not to retry. Valid rules contain one tool name or one tool call pattern. Parentheses in quotes stay literal, and invalid legacy rules are dropped from `--allowedTools`. Chat hides separate permission notices while their cards are present and shows a shortened command in the decision line. | Implemented (PR #79) |
| Phase 2 runs Claude with `--permission-prompt-tool mcp__strix__hub_permission`. An existing safe project rule can approve immediately. Otherwise the Hub holds the request for up to five minutes. An approval in that window resumes the same turn, including once decisions. On timeout, the request declines and tells the agent to stop, leaving the card available for a later after-turn approval. `x-strix-member` identifies the agent through its per-turn `agent-mcp-<id>-<nonce>.json` file. The Hub creates it exclusively with permissions 0600 after building the command, guards it through completion, failure, cancellation, or timeout, and removes orphan files on startup. Denials already decided in a turn do not reopen afterward. `MCP_TOOL_TIMEOUT` and `CLAUDE_CODE_MCP_AUTO_BACKGROUND_MS` allow the waiter to outlast Claude's default two minutes. A waiting turn retains its slot with its clock paused. Antigravity continues using phase 1. | Implemented and tested with Claude Code 2.1.337 |
| Role-scoped Always (#12) adds **Always allow for role** to Claude cards when a role exists. The API uses `decision: "always_role"` and the CLI uses `strix allow <id> role`. `permission_rules.role_id` restricts the rule to the current role during turn loading, in-turn requests, and already-allowed checks. `NULL` denotes a project-wide rule. Changing roles affects the next turn, deleting a role deletes its rules, and an existing project-wide rule prevents a redundant role-specific row. The rule list names the role. Migration v11 adds support. Antigravity uses a machine-wide settings file and lacks role-scoped Always. | Implemented for Claude |

## Messages and Token Budget

| Decision | Status |
|---|---|
| Agents use short PLAN, DONE, WIP, ASK, or BLOCKED messages identifying the work, file, and `@vai`. Write code to a file and share its path. | Implemented in server instructions |
| Role and label rooms share guidance for conclusion-first replies, verified delivery state, relevant configuration relationships, and decision questions at the end. Use Markdown tables and plain-text arrows where they clarify the answer. [Agent Responses](../playbooks/workflows/agent-responses.md) | Implemented in the shared turn prompt |
| Wake only a mentioned member in `roles` rooms, a reply target, or an assignee through `handoff` in `roles` or dependency dispatch in `labels`. An unaddressed user message wakes the Master, or the whole room if no Master exists. Other members read the message during a later turn. | Implemented |
| The message limit is about 1,500 tokens. The Hub rejects longer messages. Final replies posted by Strix are truncated at 6,000 tokens. | Implemented |
| Each agent may send 30 messages per hour by default. | Implemented |
| The context pack contains room information and role instructions on entry, reentry, role or writer changes, and new sessions. The message budget is 32,000 tokens for a new session and 8,000 on resume. The agent's old messages are capped at about 2,000 tokens each and 8,000 total. Permission events enter the pack only for an agent with an unread direct notice (#66). For omitted messages, the Hub reports a count and ID range, which the agent can retrieve through `hub_history`. Project memory, summaries, and notes were removed on 2026-12-08. | Implemented |
| Batch messages before waking an agent. For Strix-launched agents (#16), agent messages wait 20 seconds (`AGENT_BATCH_SECS`) and share the resulting turn. User and Hub messages, such as approvals, wake immediately. | Implemented |
| Open a new session with a context pack once the existing one grows too large (#15). `members.session_tokens` tracks size. Claude reads the last call's `usage` in `~/.claude/projects/*/<phiên>.jsonl`, reflecting context size after compaction. If it cannot read the transcript, it adds the new turn's JSON usage. Codex caches the rollout path and reads `last_token_usage` from `~/.codex/sessions/**/rollout-*-<phiên>.jsonl`. `turn.completed` usage is cumulative, so an unreadable file falls back to 10,000 tokens per turn. Antigravity also estimates 10,000 per turn. The Hub rolls over before the next turn at 150,000 tokens, or 500,000 when the provider reports a context window of at least 1M. Claude supplies the primary model's `modelUsage.*.contextWindow`. Until measured, including Codex and Antigravity, use 150,000. `STRIX_SESSION_TOKENS` overrides both thresholds. Rollover assigns Claude a new ID or clears Antigravity's `--conversation`, posts a room notice, and makes `hub_read` return a full context pack with recent messages, including the agent's own (about 2,000 each, 8,000 total). Restart uses the same path. | Implemented (#66). Antigravity uses a turn estimate. |

## Context and Storage

| Decision | Status |
|---|---|
| The Hub is the source of truth for room context. | Implemented |
| Keep two layers: unread messages and history. `hub_search` uses FTS5 with diacritic removal and matching `d` and `đ`. `hub_history` reads history while preserving the read position. Room summaries, room notes, and project memory were removed on 2026-12-08. | Implemented |
| Project memory formerly accepted agent proposals through `hub_remember` and `hub_forget` with user approval. It was removed with Memo on 2026-12-08. | Removed |
| Project memory formerly exported to `.strix/context.md`. Strix leaves files written before the Memo removal intact. | Removed |
| Only the Hub writes to the database. Conversation content is retained. `sweep_old_data` runs at startup and every six hours, deleting delivered inbox rows after 14 days and permission requests in any status after 90 days. Rules created from deleted requests remain. Logs go to stdout. | Implemented |

## Secretary and Memo

| Decision | Status |
|---|---|
| Remove the secretary and Memo (2026-12-08): the role and member, `claude -p --model haiku` loop, briefs, `strix ask`, `STRIX_SECRETARY`, Memo tab, room notes, project memory, summaries, and associated routes and MCP tools. The composer posts only to the room, using Master routing for unaddressed messages. Chat remains the only view. The database retains `digests`, `room_notes`, and `project_memory`. Migration v14 marks secretary members as departed and removes the secretary role. An agent holding that role becomes an observer, and handoffs to the role are removed. Existing Architect and Researcher instructions are not edited automatically to remove `hub_note`. | Implemented |
| Rename `STRIX_SECRETARY_CMD` to `STRIX_CLAUDE_CMD` and retain the old alias. Claude's base MCP file is `claude-mcp.json` in the data directory. The Hub deletes legacy `agent-mcp.json` and `secretary-mcp.json` on startup because they contain tokens. | Implemented |
| The previous design used a secretary in each room to write briefs, answer questions, delegate work, and reconnect agents (#18). Rooms had Chat and Memo tabs. | Removed |

## Master and Chat Replies

| Decision | Status |
|---|---|
| The user talks to the Master like a Claude Code session (2026-12-08). `roles` rooms identify the default Master through `roles.template_id = 'master'`. Migration v15 adds that field and upgrades existing Master roles. `labels` rooms use `rooms.master_member_id`, configurable with `POST /rooms/{code}/master` or `strix master`. | Implemented (#63) |
| Each room has one Master. `roles` rejects assigning a second Master and names the current member. `labels` updates `rooms.master_member_id` when the user selects another provider. | Implemented (#63) |
| The Hub posts the final successful reply from a Strix-launched agent (`result` for Claude, `response` for Antigravity) as chat. It wakes mentioned members without applying reply-to routing. If a non-Master turn was woken by another agent or assigned work, it also wakes the Master. A Master reply wakes only mentioned members. At the hourly limit, the Hub still posts without waking anyone. | Implemented. Real-provider verification pending. |
| Skip empty replies, exact duplicates already posted through `hub_post` in the turn, replies from stopped or failed turns, and replies from replaced, departed, observing, or unassigned members. The historical invite flow used `hub_post` for window sessions. | Implemented |
| A turn triggered only by a Hub event such as approval or Resume does not automatically wake the Master on reply. | Implemented. Known limit. |
| Chat displays “<vai> is working…” for the active turn even if `hub_status` reports done or waiting during it. The composer shows when it is addressing the Master. Add agent defaults to Master if none exists and locks the Master choice once filled, including in the role picker and Members. Startup resets interrupted turns to waiting. | Implemented |
| The user can see plan steps, the current tool, and the last 20 completed tools in `MemberView.activity` from `/api`. The Hub parses streaming stdout line by line (`claude -p --output-format stream-json --verbose` and `agy --output-format stream-json`). Plans come from `hub_plan` or Antigravity `update_steps`. Headless Claude lacks its usual todo tool. `ActivityGuard` clears in-memory activity at turn end. In `labels` rooms, `SaveTaskActivityGuard` in `run_spawned` saves `run_seconds`, `tool_count`, `steps_json`, and `tools_json` on `tasks` so `TaskBlock` can display activity after the turn. Stdout retained to parse the final result includes `init`/`result` events and non-event lines (about 4–8 MB), excluding tool results. | Implemented (#63). Hub tested against real Claude in the legacy flow. Full desktop verification with real providers is pending. |
| Chat uses `marked.lexer` to render agent Markdown as React components (#67). It displays raw HTML as text and blocks remote images. Initial `DONE`, `ASK`, `BLOCKED`, `PLAN`, or `WIP` markers become badges. File URLs such as `file:///...#L12-L40`, bare paths, and `:12` suffixes become file chips, which open the read-only in-app viewer. `read_local_file` resolves an absolute path to a regular file, reads up to 2 MB of text or 10 MB of supported images (PNG, JPEG, GIF, WebP, BMP, ICO), treats SVG as text, and rejects binary files with a NUL byte in the first 8 KB. It reports truncated text. A line range shows line numbers, highlights the range, and scrolls to it. Relative path chips are disabled. Web links use `openUrl` with `http://*` or `https://*` capabilities. Other schemes are shown as plain text. Code blocks show the language and Copy action. The message toolbar supports Copy and Raw / Formatted. | Implemented. Desktop verification pending. |
| Chat shows a loading state until the first message read succeeds, and names failed reads of messages, tasks, permission requests, the room, or files. Action errors can be dismissed. Handoff buttons stay disabled while a decision is pending. | Implemented |

## Attachments

| Decision | Status |
|---|---|
| Users can pick, drop, or paste files into chat, up to 25 MB per file. The Hub stores uploads in `.strix/files/`, displays them on the message, and supplies the path to the agent. Removing a chip before sending or leaving the room deletes its row with `DELETE /api/rooms/{code}/files/{id}`. The Hub also deletes the file if its content is unchanged and no other row references it. Each upload gets a new file even when name and content match. If saving an attachment fails, the Hub removes only the new upload or agent copy and keeps existing files (#151). An unsent file remains when the app exits. Pasting from Word or Excel with text and a rendered image pastes the text. | Implemented. Desktop verification pending. |
| `hub_attach(path, note)` creates a `FILE <đường dẫn>` message and an `attachments` row with name, type, size, and SHA-256. | Implemented |
| An agent file already in the project stays at its original relative path. An external file is copied into `.strix/files/`. | Implemented |
| The Hub writes `.strix/.gitignore` for copied files and keeps the project's root `.gitignore` intact. | Implemented |
| Each file is limited to 25 MB. Agents read attachments by path from disk. | Implemented |
| Chat shows file cards and provides Markdown Preview / Source and an image lightbox with zoom. Attachment responses carry `Content-Security-Policy: sandbox` and `nosniff`. | Implemented |

## Design Canvas

| Decision | Status |
|---|---|
| A design is a self-contained HTML file under `.strix/canvas/<page>/<Tên>.html`. This avoids a collision with a project's `canvas/` and lets Git track artboards. The Hub reads a legacy root `canvas/` until `.strix/canvas/` appears. The original Designer role instructions did not update automatically. Each subdirectory is a page and each file an artboard. Agents write through their own tools without spending Hub tokens to transfer content. | Implemented in conventions and server instructions |
| The UI isolates each artboard in a sandboxed iframe, without `allow-same-origin` or access to external networks. | Implemented |
| The canvas icon opens a right panel and narrows chat to about 420 px. The divider and Canvas slide together from the right when opened and back to the right when closed over 220 ms unless the user prefers reduced motion. Both panes keep their final widths during the slide to avoid repeatedly fitting artboards. The divider enforces minimum widths of 320 px for chat and 360 px for canvas. Double-click restores 420 px, and the app stores the width locally. | Implemented |
| The canvas toolbar selects a page and shows all or one artboard. It also offers Run, open-folder, expand, and close actions. The bottom toolbar exposes Select, Pan, Comment, first artboard (Shift+1), and Ask Designer. Zoom sits at the lower right. Run/Stop (#26) opens the selected artboard, or the page's first artboard by default, across the canvas. It uses `sandbox="allow-scripts"`. Stop or Esc exits. Play, expand, and double-click remain shortcuts. | Implemented (#26) |
| The default Designer writes designs under `.strix/canvas/` and reports DONE with the file path. | Implemented |
| A canvas comment becomes a normally routed `@vai` message, addressed to Designer by default. It contains the artboard path and coordinates. Cross-origin separation prevents selector capture. | Partial |
| The Hub checks active rooms for canvas changes every 10 seconds and increments the room's canvas version so the UI reloads. Canvas changes do not add chat messages. | Implemented |
| A project can keep a shared component kit in `<canvas>/_kit/`. An artboard that declares `<meta name="strix:kit" content="kit.css">` gets the stylesheet injected by `read_canvas` as `<style data-strix-kit>` at the start of `<head>`, so its own CSS can still override the kit and `SANDBOX_CSP` stays unchanged. The value must be a `.css` file name in `_kit/` that resolves inside the canvas folder, is at most 1 MB, is UTF-8, and has no `</style`. Otherwise the artboard is served with a visible warning strip instead. Artboards without the meta are served unchanged. Editing `_kit/*.css` advances the canvas version. | Implemented (#118) |
| The design kit rule is written once as `DESIGN_KIT_RULE` in `rooms/design_rules.rs` and reused by the MCP server instructions, the built-in `Design` label, and the default `Designer` role. Stock Designer instructions upgrade only when `edited = 0`. The context pack of a `Design` label member or a `Designer` role adds a **Design kit** section with the class list from the project's `_kit/kit.css`. | Implemented (#64) |
| In projects with `_kit/`, the watcher lints artboards added or changed since the previous scan, outside the `_kit` page: missing `strix:kit` meta, a declared kit that serving would not apply, hard-coded colors (`#hex`, `rgb(`, `hsl(`) or `font-family` in `<style>` and `style` attributes, and classes redeclared from the declared kit. Values built from `var(...)`, CSS-wide keywords, `url(#id)`, content inside `<svg>`, and HTML comments are ignored. Nested CSS rules are checked. Each artboard with problems adds one room event. The lint neither blocks saving nor edits files, and does not wake agents. The first scan after Hub startup reports nothing. | Implemented (#64) |
| A Canvas comment or **Ask Designer** form sends once per submission. A pending send preserves a draft created or edited afterward. Escape hides the Ask form and preserves its draft. Moving a comment pin within its page keeps the comment text. | Implemented |

## Git Branches and Pull Requests

| Decision | Status |
|---|---|
| The Hub reads Git status for the project and each agent worktree: branch, upstream, commits ahead and behind, and modified file count. | Implemented |
| Use `git status --porcelain=v2 --branch` every 10 seconds for rooms active within the last hour. This works across worktrees without watching `.git` internals. | Implemented |
| Read PRs using the user's existing `gh` session. If `gh` is missing, skip PR checks. | Implemented |
| Attach a PR to a room from the room branch, an agent message containing a PR link or `PR #số`, or explicit user linking. | Implemented |
| Check PRs when a branch was just pushed or a PR was linked, and every two minutes while the room is active. Manual refresh is available. Stop polling merged or closed PRs. Authentication and network errors produce a warning while Git monitoring continues. ETag support is pending. | Implemented |
| Changes in CI, review, conflicts, merge, and close state create a short room event for agents to read on their next turn. | Implemented |
| The room header has a branch icon with a PR status dot. It opens Environment and changes, which shows the directory, branch, repository, Instructions, Context, Agents, Permissions, and Changes. | Implemented |

## Disconnected Members

| Decision | Status |
|---|---|
| States include working, listening, sleeping, disconnected, removed, and wake failure. Strix-launched agents sleep between turns (`waiting`, **Asleep**). A failed wake records `members.wake_error` (red **Wake failed**). A successful turn or Restart clears it. `offline` was for window sessions that stopped calling the Hub for two minutes. Issue #83 removed that flow. Migration v12 adds wake errors. | Implemented (#16) |
| Historical window sessions were marked offline after two minutes without a Hub call. The Hub posted an event and returned the member to active on reconnect. | Removed (#83), including the disconnect scan |
| Messages remain queued for a disconnected member until it returns. | Implemented |
| Recover by resuming an old session, restarting into a new one, or removing the member. Historical replacement invites transferred role and write access to the replacement. | Implemented. Replacement invites were removed in #83. |
| **Resume** (`POST /members/{id}/resume`) appears for a disconnected or failed agent (#19). Strix stops any active turn, clears wake error and retry cooldown, and reuses the saved session through `--resume` or `--conversation`. The resume event wakes the agent even if the inbox is otherwise empty. A failure from a turn started before Resume does not set a new error or cooldown. Without a saved session, the next turn starts one. Historical `room_url`/`member_key` instructions for window sessions were removed in #83. Restart also clears cooldown. | Implemented |
| Room messages and approval cards supply the user-facing detail. A separate terminal-view panel was dropped. | Removed |

## Host Resources

| Decision | Status |
|---|---|
| The Hub queues turns that exceed the parallel limit. See the [agent lifecycle](../architecture/technical-spec.md#6-agents-launched-by-strix-agents). | Implemented |
| The historical window flow offered to close an idle listening session after 15 minutes of `hub_wait` calls without a wake message or other tool use. A gap of more than two minutes restarted the clock. The Hub recorded a room event and marked the member `waiting` via `members.slept_at`, preserving its inbox. Calling the Hub or using Resume reset the clock. Resume, replacement, and removal still worked. Strix-launched agents, observers, unassigned agents, and participants waiting on approvals or handoffs were exempt. After calling a teammate, handing off, or sending ASK or BLOCKED, an agent could wait up to an hour. Migration v13 added support. | Removed (#83), along with window sessions and `hub_wait` |
| On Windows, every turn runs in its own Job Object. The child is created suspended, assigned to the job, then resumed to capture the whole tree. Completion, timeout, Restart, Resume, removal, or Hub shutdown terminates the job, including descendants. The main process exiting ends the turn even if a descendant still holds stdout. The default per-process allocation limit is 8192 MB, configurable with `STRIX_MEM_LIMIT_MB`. `off` or `0` removes the memory limit while keeping the job. Errors identify a process that hit the limit. The Hub logs assignment failure and still runs the turn. | Implemented (#21) |
| On Windows, `GlobalMemoryStatusEx` pauses new agent turns under about 15% free physical RAM, including turns already queued. Existing turns run on. Messages and requests are retained without failures or cooldown. Scheduling resumes once free RAM exceeds the threshold by five percentage points (20% by default). Affected rooms receive one pause and one resume event alongside an on-screen banner. These events do not wake agents. Configure `STRIX_MEM_MIN_FREE_PCT`, with `off` or `0` disabling the guard. | Implemented (#22) |
| `agy -p` can hang without a terminal (google-antigravity/antigravity-cli#318), so Strix sets `--print-timeout` to the turn limit. Windows 11 tests with `agy` 1.5.25 used no console, null stdin, piped output, and `--output-format json`. Three fresh turns, one resumed conversation, and one Job Object turn completed without ConPTY. The test also tried `claude -p`. Long turns remain unverified. When Antigravity denies a command it can still return `SUCCESS` with empty `response` and `denied_actions`. Strix does not parse that field yet. | Verified for the tested cases (#23) |

## Remaining Limits

- Installer signing is tracked in issue #29.
- The sidebar shows pending permission request counts. The Hub writes logs to stdout.
- The Hub reads artboards from `.strix/canvas/`. Enforcing this location when agents write artboards is still a proposal.
