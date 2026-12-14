---
type: Reference
title: Permissions and Approval
description: Write policy, permission requests, and approval decisions during or after a turn.
tags: [ddd, permissions, approvals]
status: stable
generated: { by: codex/gpt-6, at: "2026-12-11T13:54:16Z" }
sources:
  - id: permission-policy
    resource: https://github.com/startfirstbyte/strix/blob/7d19a70e30e86b4b1dfd0cf73e10d451fbf92dc0/crates/hub/src/permissions/mod.rs
    title: Write policy and permission request handling
---

# Permissions and Approval

The write policy determines which members may write files. A permission request appears as a card where the user decides whether an agent can perform an operation. An approved rule can be reused within its assigned scope, such as a project or role.

## Write Access in Labels and Roles Rooms

`write_policy` checks the `writes_code` label in `labels` rooms and `writer_member_id` in `roles` rooms. Agent Execution uses `WritePolicy` to prepare the turn. Enforcement depends on the CLI adapter.[^permission-policy] [Agent Execution](agent-execution.md).

## Room Permission Mode

The desktop composer sets `rooms.permission_mode` for Strix-managed agents. New rooms start in Auto. A room upgraded from schema v19 uses its existing provider rules until the user selects a mode. Each turn takes a snapshot after acquiring an execution slot, including on a resumed session. Room handoffs use the workflow mode.

A Full access confirmation is stored in Hub memory for one eligible writer and one provider session. Enabling it requires a key that the desktop app keeps in memory, so a Hub started with `strix serve` cannot enable it. Agents receive a separate token, new at each Hub start, that opens `/mcp` only. An agent that can read the Strix data directory can still read the user token and call other `/api` routes, including approval decisions. A turn stopped by revoking the grant is not run again; send a new message to continue. The room's stored mode remains the fallback. A fresh session is bound to the identity reported by its first turn. Replacing or restarting the session, revoking the grant, or removing writer eligibility cancels a running Full access turn. Switch out of Plan before confirming a grant. Before launching a Full access process, the Hub rechecks that the writer, session, and confirmation are still current.

| Choice | Behavior |
| --- | --- |
| Auto | Codex writers use the workspace-write sandbox, with sandbox networking disabled and on-request approvals sent to Strix. Read-only Codex members use a read-only sandbox with escalation disabled. On native Windows, Claude Code permits ordinary project edits for writers and asks in Strix before shell or web actions. Standard Antigravity sessions run `accept-edits` with agy's sandbox and deny web reads and requests, access outside the workspace, and configured MCP servers other than Strix. On native Windows, writers run native commands inside the sandbox without a card; macOS and Linux deny native commands, so Linux has no shell tool. Isolated Antigravity sessions allow ordinary writes and block commands and deletions. |
| Full access | The confirmed writer uses Claude Code's `bypassPermissions`, Codex's `danger-full-access` sandbox selection with approval policy `never`, or Antigravity's session-only `always-proceed` tool permission. The provider still applies its managed or machine policy. Restart an isolated Antigravity session before confirming a standard session. |
| Manual | Claude Code, Codex, and isolated Antigravity route eligible edits and shell requests through approval cards. Claude project edits require a one-time decision while the edit is pending, even if a saved rule covers the file. Codex checks the policy reported by App Server before starting the turn. |
| Accept edits | Claude Code, Codex, and isolated Antigravity automatically permit eligible edits for writers and ask for commands that need approval. |
| Plan | Claude Code uses restricted mode with read-only tools and hooks disabled. Codex uses a read-only sandbox with local execution rules, hooks, plugins, and app connectors disabled. Isolated Antigravity reads through the Hub. Strix publishes the proposal as a chat reply and blocks task updates, attachments, and permission requests during the turn. |

Codex Auto starts or resumes the App Server thread with the user as reviewer. Strix checks the reported sandbox and reviewer before starting model work and sends the applicable sandbox policy again at turn start. Auto requires disabled external MCP servers and an unmanaged configuration. Strix asks App Server which configuration layers are active and checks their `rules/` directories. A `.rules` file in any active layer prevents startup because saved rules can authorize commands outside the sandbox without an approval request. Strix leaves saved rules in place. On Windows, configure a supported sandbox in the Codex user configuration. A disposable profile with `[windows]` and `sandbox = "unelevated"` reports workspace write, sandbox networking disabled, and the user reviewer on Codex CLI 0.177.3. Strix declines to start the turn if the reported policy differs. The provider must submit an eligible command or edit request to Strix for a card. Approval behavior for real actions and each OS sandbox needs live verification.

Claude Code Auto uses `--restricted` with `acceptEdits` for writers on native Windows. Shell commands, including tests, require one-time approval because this configuration has no native shell sandbox. Bash, PowerShell, WebFetch and WebSearch are unavailable to read-only members. The Hub checks for an unmanaged personal sign-in before starting or resuming. macOS and Linux turns end with an explanation while their policies await verification.

Each Claude Auto turn loads the `permissions.deny` and `permissions.ask` lists from the Claude user settings directory (`CLAUDE_CONFIG_DIR` or `~/.claude`) and the project's `.claude/settings.json` and `.claude/settings.local.json`. The adapter passes those restrictions and the required review rules to Claude in `--settings`. Claude evaluates deny rules before ask rules. If a rule uses a file pattern anchored at the user settings directory or uses a file pattern exception, the turn stops because combining sources can change what the rule matches. The restricted profile omits user and project allow rules, saved Strix rules, hooks, automatic memory, and extra MCP servers. Changes to these source files take effect at the next turn. [Claude permission precedence](https://code.claude.com/docs/en/permissions#manage-permissions) · [Claude settings locations](https://code.claude.com/docs/en/settings#settings-files-and-who-they-affect).

Changing the room's permission mode retires unused one-time rules for that room. Saving the same mode preserves them. Permanent rules and decisions already delivered to a running turn remain in effect under their existing policies.

Standard Antigravity Auto writers use `hub_run_command` for commands that need to leave the sandbox on Windows, and for every shell command on macOS. On Windows the Hub passes `proceed-in-sandbox`, and headless `agy` denies a request to bypass the sandbox, which ends the turn with a BLOCKED reply. A saved `command` or `unsandboxed` allow rule would run outside the sandbox, so each Auto turn also denies the rules listed in `~/.gemini/antigravity-cli/settings.json`; those commands then go through `hub_run_command`. Verified with `agy` 1.5.30 on Windows 11: a write outside the project and a network request failed inside the sandbox, a bypass request was denied, and the added deny rule blocked a matching allow rule. The permission card shows the shell, exact script, and project directory. After Allow once, the Hub runs the script as the desktop user with PowerShell 7 from PATH on Windows or `/bin/sh` on macOS. Denial, expiry and turn cancellation stop the request. Execution times out after two minutes. Approval grants no saved command rule. Plan, read-only turns and isolated Auto sessions are ineligible.

Claude Auto approvals, Claude Manual edits, Codex App Server approvals, and Antigravity approvals authorize one action in the active turn. Strix expires the card if the turn ends, the approval times out, or the provider disconnects before receiving a decision. Claude edit cards show the target path and complete proposed tool input. Strix declines incomplete edits and rejects approval summaries over 20,000 bytes. Split large changes into smaller requests and retry. A declined Claude Auto action or an Antigravity refusal blocks implicit task completion.

Codex edit cards label each change as Add, Delete, Update, or Move. Command cards show the working directory relative to the project root (`.`). Room decision events summarize the first edit header and omit proposed file contents.

Isolated Antigravity reads and writes UTF-8 text files up to 256 KiB without NUL bytes. The worker can retrieve omitted messages through history and read text uploads shared in the room by turn admission. The upload directory remains unavailable for listing, edits, and deletions. A permitted write can create missing parent directories. In Manual mode, directories are created only after approval. In label rooms, an isolated Master can delegate tasks without the Code label. Assignees can report progress and the Master can cancel tasks. Plan blocks these task changes.

Claude Code Plan requires a CLI with restricted mode and an unmanaged personal sign-in. Codex Plan checks App Server for managed requirements and enabled external MCP servers before launching. When the Hub cannot verify the provider's Plan policy, the turn ends with an explanation. [Claude Code hooks](https://code.claude.com/docs/en/hooks#disable-or-remove-hooks) · [Codex App Server](https://learn.chatgpt.com/docs/app-server#read-admin-requirements-configrequirementsread).

The Auto option lists provider limits. Web search stays available in Auto without a card for Codex, limited to its cached index, and for standard Antigravity sessions through `search_web`. Claude Code asks before each search. MCP servers that an Antigravity plugin adds are not covered by the deny list. [Antigravity execution modes](https://antigravity.google/docs/cli/modes/#requirements-and-limitations).

Antigravity requires Windows, PowerShell 7, and a dedicated AppContainer sign-in for Manual, Accept edits, and Plan. From the Strix desktop installation folder or the repository root, run `pwsh -NoProfile -File scripts/antigravity-worker.ps1 -Login`. From the extracted Windows CLI bundle, run `pwsh -NoProfile -File antigravity-worker.ps1 -Login`. Add `-Executable` with the path to the native `agy.exe` if it is outside PATH. Complete Google sign-in and reopen the room to refresh the available modes. The first isolated turn starts a separate conversation with a fresh room briefing. Later turns, including Auto, resume that conversation. The Hub handles file operations and PowerShell approval cards and records execution actions in task activity.

When a room enters Plan, running execution turns can still read messages posted before the switch. Later messages stay queued for the next turn. `hub_read`, `hub_history`, and `hub_search` use the first boundary across repeated switches, including attachment name searches. Plan turns read through their admission snapshot. The Hub freezes the task briefing at the same cutoff, including the assignment, dependency replies, notes, and attachment paths. Later changes appear on a subsequent turn.

If an isolated Antigravity session loses its worker environment, restore the environment to resume the same session. To start a standard session, select Auto and use Restart. Resume retains the isolated session.

Codex approval history records the user decision separately from delivery. A failed RPC write marks delivery failed. A disconnect or Hub restart before confirmation leaves delivery unconfirmed. Strix never retries that decision. A confirmed delivery can still lead to a failed command. If a Codex task turn includes a declined edit or command, Strix marks the final reply as blocked and preserves the provider’s explanation. Explicit task updates retain precedence.

When Claude reports a Manual edit denial in its final result, a user denies a Claude Manual edit, the card expires, or Strix rejects an incomplete or oversized edit, an ordinary final reply leaves the assigned task blocked and its dependents waiting. An explicit task update still takes precedence.

If a queued assignment is the only reason to start a turn, entering Plan defers it without launching the provider or resetting the session. A separate chat request can still start a Plan turn and trigger session rollover while the assignment waits.

After 24 actions, isolated Antigravity receives the last result and one chance to answer. If it requests another action, Strix skips that action and reports the turn as blocked.

Leaving Plan records a follow-up requirement for the room and defers pending chat and assignment wakes, including work still waiting for a slot. The requirement persists across Hub restarts. The first user message in an execution mode releases deferred work. A retry after that message can start when the preceding turn settles. Plan activity stays separate from task metrics.

## Antigravity Auto and interrupted commands

An Antigravity command error alone cannot establish who denied access. A Strix denial ends the operation. A grant wakes the agent for a later turn and cannot override provider policy. Standard Antigravity rules apply by executable name in machine-wide settings. Never put credentials in a permission request.

When the Hub restarts during an Antigravity Auto turn, it posts a room event pointing to a pending card or reporting an unconfirmed outcome. The event does not replay the command. Before retrying GitHub issue creation, the agent must check open and closed issues in the target repository and stop if the outcome remains uncertain. The agent verifies the issue URL before reporting success.

An Antigravity task with a pending, unexpired Strix card stays on hold across a restart. The decision wakes the task. Provider-native requests expire when the process ends. Startup retires any one-time Antigravity grant already written to settings, even if the command outcome is unknown. An unused grant that never reached settings remains available.

## Approval Delivery During a Turn

An in-turn waiter is a pending call that can resume the same turn after the user decides. For a Claude turn that is waiting, the Hub registers the waiter before releasing the database lock. It delivers the answer after the transaction commits. Preserve the lock order by acquiring `conn` before `prompt_waits`. For a card without a rule, the final waiter to time out closes the card.[^permission-policy]

## Trace an Allow Decision

`POST /api/permissions/{id}` calls `Hub::decide_permission`. If **Allow** fails to resume Claude, follow the decision to the pending waiter. Check the transaction commit and waiter before inspecting the adapter. [Decision handler](../../crates/hub/src/permissions/mod.rs) · [Pending waiters](../../crates/hub/src/permissions/prompt_waits.rs) · [Provider decisions](../design/decisions.md#rooms-roles-and-permissions).

[^permission-policy]: [permissions/mod.rs](../../crates/hub/src/permissions/mod.rs) handles write policy and permission decisions.
