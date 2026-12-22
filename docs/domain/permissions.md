---
type: Reference
title: Permissions and Approval
description: Write policy, permission requests, and approval decisions during or after a turn.
tags: [ddd, permissions, approvals]
status: stable
generated: { by: codex/gpt-6, at: "2026-12-11T13:54:16Z" }
sources:
  - id: permission-policy
    resource: https://github.com/startfirstbyte/strix/tree/de90762a01c5bed116dd510158c8fb24af9402fa/crates/hub/src/permissions
    title: Write policy and permission request handling
---

# Permissions and Approval

The write policy determines which members may write files. A permission request appears as a card where the user decides whether an agent can perform an operation. An approved rule can be reused within its assigned scope, such as a project.

## Write Access

The Hub captures turn access at admission. The executing task grants write access when its label has `writes_code = 1` or is built-in Testing or Design. For these turns, `write_policy` grants write access while the task is running and has no `waiting_on` value. A user chat turn with no executing task has write access for the turn. Member labels prioritize task assignment. Agent Execution uses `WritePolicy` to prepare the turn. Enforcement depends on the CLI adapter.[^permission-policy] [Agent Execution](agent-execution.md).

## Room Permission Mode

The desktop composer sets `rooms.permission_mode` for Strix-managed agents. New rooms start in Auto. A room upgraded from schema v19 uses its existing provider rules until the user selects a mode. Each turn takes a snapshot at admission, including on a resumed session.

A Full access confirmation is stored in Hub memory for all eligible writers in the room. Enabling it requires a key that the desktop app keeps in memory, so a Hub started with `strix serve` cannot enable it. Agents receive a separate token, new at each Hub start, that opens `/mcp` only. An agent that can read the Strix data directory can still read the user token and call other `/api` routes, including approval decisions. A turn stopped by revoking the grant is not run again; send a new message to continue. The room's stored mode remains the fallback on revoke or Hub restart. Removing a member cancels that member's running Full access turn. When the last eligible writer leaves, the Hub clears the room grant and posts a room event, so a writer added later needs a new confirmation. Any eligible provider can use a confirmed room grant during a write turn, regardless of member labels. Read turns and isolated Antigravity sessions stay on the room's base mode. Before launching a Full access process, the Hub rechecks that the room grant and turn are still current.

| Choice | Behavior |
| --- | --- |
| Auto | Each writer uses its provider's own automatic mode: agy's native Auto (`--mode auto --sandbox`), Claude Code's Accept edits (`acceptEdits`), or Codex's Approve for me (workspace-write sandbox, `on-request` approvals, `auto_review` reviewer). Claude Code asks in Strix before shell or web actions. Codex and agy review their own requests without a Strix card. Members who cannot write stay read-only. Isolated Antigravity sessions allow ordinary writes and block commands and deletions. |
| Full access | Every eligible writer in the room uses Antigravity's session-only Turbo tool permission (`always-proceed`), Claude Code's native `auto` mode (`--permission-mode auto`), or Codex's Full Access (`--sandbox danger-full-access` with approval policy `never`). Non-writers and isolated Antigravity sessions stay on the room's base mode. The provider still applies its managed or machine policy. Restart an isolated Antigravity session before using Full access on it. |
| Manual | Claude Code, Codex, and isolated Antigravity route eligible edits and shell requests through approval cards. Claude project edits require a one-time decision while the edit is pending, even if a saved rule covers the file. Codex checks the policy reported by App Server before starting the turn. |
| Accept edits | Claude Code, Codex, and isolated Antigravity automatically permit eligible edits for writers and ask for commands that need approval. |

Codex Auto starts or resumes the App Server thread with `auto_review` as reviewer for writers ("Approve for me") and the user as reviewer for read-only members, who cannot escalate. Strix checks the reported sandbox and reviewer before starting model work and sends the applicable sandbox policy again at turn start. Sandbox networking stays disabled. Auto requires an unmanaged configuration. Writers keep their configured MCP servers, which run outside the sandbox. Read-only members require external MCP servers to be disabled. Saved `.rules` files apply as they do in Codex itself. On Windows, configure a supported sandbox in the Codex user configuration. Strix declines to start the turn if the reported policy differs. Approval behavior for real actions and each OS sandbox needs live verification.

Claude Code Auto uses `--restricted` with `acceptEdits` for writers. Shell commands, including tests, require one-time approval because this configuration has no native shell sandbox. Bash, PowerShell, WebFetch and WebSearch are unavailable to read-only members. Auto writers can start subagents. A subagent inherits the turn's tools, approval rules and project directory limit, so its shell and web actions need the same approval. Read-only turns have no subagents. The Hub checks for an unmanaged personal sign-in before starting or resuming. Approval cards were first checked on Windows; see the design decisions for the status of other platforms.

Each Claude Auto turn loads the `permissions.deny` and `permissions.ask` lists from the Claude user settings directory (`CLAUDE_CONFIG_DIR` or `~/.claude`) and the project's `.claude/settings.json` and `.claude/settings.local.json`. The adapter passes those restrictions and the required review rules to Claude in `--settings`. Claude evaluates deny rules before ask rules. If a rule uses a file pattern anchored at the user settings directory or uses a file pattern exception, the turn stops because combining sources can change what the rule matches. The restricted profile omits user and project allow rules, saved Strix rules, hooks, automatic memory, and extra MCP servers. Changes to these source files take effect at the next turn. [Claude permission precedence](https://code.claude.com/docs/en/permissions#manage-permissions) · [Claude settings locations](https://code.claude.com/docs/en/settings#settings-files-and-who-they-affect).

Changing the room's permission mode retires unused one-time rules for that room. Saving the same mode preserves them. Permanent rules and decisions already delivered to a running turn remain in effect under their existing policies.

Standard Antigravity Auto writers run in agy's native Auto mode. agy runs commands in its terminal sandbox and reviews requests to leave it. It can create files outside the project inside version-controlled repositories without asking. A saved `command` or `unsandboxed` allow rule applies. Each turn still denies configured MCP servers other than Strix. A headless request that agy cannot approve is denied and ends the turn with a BLOCKED reply; on Windows and macOS the agent can instead use `hub_run_command`. The permission card shows the shell, exact script, and project directory. After Allow once, the Hub runs the script as the desktop user with PowerShell 7 from PATH on Windows or `/bin/sh` on macOS. Denial, expiry and turn cancellation stop the request. Execution times out after two minutes. Approval grants no saved command rule. Read-only turns and isolated Auto sessions are ineligible. Verified with `agy` 1.5.31 on macOS in a disposable directory: headless `--mode auto --sandbox` wrote a file and ran `echo`.

Claude Auto approvals, Claude Manual edits, Codex App Server approvals, and Antigravity approvals authorize one action in the active turn. Strix expires the card if the turn ends, the approval times out, or the provider disconnects before receiving a decision. Claude edit cards show the target path and complete proposed tool input. Strix declines incomplete edits and rejects approval summaries over 20,000 bytes. Split large changes into smaller requests and retry. A declined Claude Auto action or an Antigravity refusal blocks implicit task completion.

Codex edit cards label each change as Add, Delete, Update, or Move. Command cards show the working directory relative to the project root (`.`). Room decision events summarize the first edit header and omit proposed file contents.

Isolated Antigravity reads and writes UTF-8 text files up to 256 KiB without NUL bytes. The worker can retrieve omitted messages through history and read text uploads shared in the room by turn admission. The upload directory remains unavailable for listing, edits, and deletions. A permitted write can create missing parent directories. In Manual mode, directories are created only after approval. In a room, an isolated Master can delegate tasks without the Code label. Assignees can report progress and the Master can cancel tasks.

Auto has provider limits that the composer menu does not list. Web search stays available in Auto without a card for Codex, limited to its cached index. agy reviews web requests itself. Claude Code asks before each search. MCP servers that an Antigravity plugin adds are not covered by the deny list. [Antigravity execution modes](https://antigravity.google/docs/cli/modes/#requirements-and-limitations).

Antigravity requires Windows, PowerShell 7, and a dedicated AppContainer sign-in for legacy Manual and Accept edits rooms. From the Strix desktop installation folder or the repository root, run `pwsh -NoProfile -File scripts/antigravity-worker.ps1 -Login`. From the extracted Windows CLI bundle, run `pwsh -NoProfile -File antigravity-worker.ps1 -Login`. Add `-Executable` with the path to the native `agy.exe` if it is outside PATH. Complete Google sign-in and reopen the room to refresh the available modes. The first isolated turn starts a separate conversation with a fresh room briefing. Later turns, including Auto, resume that conversation. The Hub handles file operations and PowerShell approval cards and records execution actions in task activity.

If an isolated Antigravity session loses its worker environment, restore the environment to resume the same session. To start a standard session, select Auto and use Restart. Resume retains the isolated session.

Codex approval history records the user decision separately from delivery. A failed RPC write marks delivery failed. A disconnect or Hub restart before confirmation leaves delivery unconfirmed. Strix never retries that decision. A confirmed delivery can still lead to a failed command. If a Codex task turn includes a declined edit or command, Strix marks the final reply as blocked and preserves the provider’s explanation. Explicit task updates retain precedence.

When Claude reports a Manual edit denial in its final result, a user denies a Claude Manual edit, the card expires, or Strix rejects an incomplete or oversized edit, an ordinary final reply leaves the assigned task blocked and its dependents waiting. An explicit task update still takes precedence.

After 24 actions, isolated Antigravity receives the last result and one chance to answer. If it requests another action, Strix skips that action and reports the turn as blocked.

## Skill Scripts

A script bundled in a skill revision runs only through `hub_skill_run`, never through the provider's shell. The Hub reads the script from the revision the agent loaded in the turn, checks its SHA-256, and shows a card with the skill, revision, script, interpreter, hash, program, project directory, and the whole script. The card appears in every room permission mode, Full access included, and saves no permission rule. **Allow once** grants one run. After approval, the Hub checks the turn, access, script, and hash again, writes the bytes to a new private folder under the Strix data directory (not the system temp folder, which a provider sandbox may write), checks them on disk, and runs the interpreter in the project directory as the desktop user with a two-minute limit. Python runs with `-I`. When the script exits or reaches the limit, the Hub stops the background processes it started, and it does not wait for a stream that a leftover process holds open. The provider sandbox does not apply. A second request for a script whose card is still waiting is refused, and a project folder inside the Strix data directory is refused. Scripts with hidden or bidirectional control characters cannot be saved, so the card shows exactly what runs. Read-only turns are refused. A room event records each run and its exit status. [Skills library decisions](../design/decisions.md#skills-library).

**Always allow this script** lets later runs of the same script in the same project go without a card. It is offered on a script card that is not risky, in a project room, when the turn runs in Auto, Accept edits, or Full access. Manual mode asks every time. The same agent cannot start a script again while it is still running. If the turn stops a running script, a room event says so. A trust is bound to the project, skill, script name, and SHA-256, so it covers every agent of the project, and Strix asks again when the script changes or is renamed. Read-only turns, hash mismatches, the write policy, and the risky-text check still apply. The room event of a run without a card says so and shows the start of the hash. The user revokes a trust under **Always allowed** in the skill editor. The hash covers only the script itself: a project file or command that the script calls can change without a new card, and the script runs outside the provider sandbox.

## Antigravity Auto and interrupted commands

An Antigravity command error alone cannot establish who denied access. A Strix denial ends the operation. A grant wakes the agent for a later turn and cannot override provider policy. Standard Antigravity rules apply by executable name in machine-wide settings. Never put credentials in a permission request.

When the Hub restarts during an Antigravity Auto turn, it posts a room event pointing to a pending card or reporting an unconfirmed outcome. The event does not replay the command. Before retrying GitHub issue creation, the agent must check open and closed issues in the target repository and stop if the outcome remains uncertain. The agent verifies the issue URL before reporting success.

An Antigravity task with a pending, unexpired Strix card stays on hold across a restart. The decision wakes the task. Provider-native requests expire when the process ends. Startup retires any one-time Antigravity grant already written to settings, even if the command outcome is unknown. An unused grant that never reached settings remains available.

## Approval Delivery During a Turn

An in-turn waiter is a pending call that can resume the same turn after the user decides. For a Claude turn that is waiting, the Hub registers the waiter before releasing the database lock. It delivers the answer after the transaction commits. Preserve the lock order by acquiring `conn` before `prompt_waits`. For a card without a rule, the final waiter to time out closes the card.[^permission-policy]

## Trace a Denial

Find `Permission denied` in the [local logs](../architecture/technical-spec.md#local-logs). Use `request` to look up the original card in `permission_requests`. A blocked action without a card adds no database row. The log omits the command, path, user note and denial message.

A user decision is logged after the transaction commits and delivery or fallback succeeds. A waiter that receives the decision does not log it again. `expired` includes a timeout that blocks the current action while a reusable card stays open. Check the card status before retrying. `provider_exit` identifies a Claude block first reported in the final turn result.

## Trace an Allow Decision

`POST /api/permissions/{id}` calls `Hub::decide_permission`. If **Allow** fails to resume Claude, follow the decision to the pending waiter. Check the transaction commit and waiter before inspecting the adapter. [Decision handler](../../crates/hub/src/permissions/decision.rs) · [Pending waiters](../../crates/hub/src/permissions/prompt_waits.rs) · [Provider decisions](../design/decisions.md#rooms-roles-and-permissions).

[^permission-policy]: [policy.rs](../../crates/hub/src/permissions/policy.rs) checks write access. [decision.rs](../../crates/hub/src/permissions/decision.rs) records and delivers decisions.
