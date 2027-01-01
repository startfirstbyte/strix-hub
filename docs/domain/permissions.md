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

## Local MCP storage

The desktop Hub uses macOS Keychain, Windows Credential Manager or Linux Secret Service for environment values and the signing key. SQLite stores environment names and a random reference. Server settings and tool policies must pass signature verification before launch. A mismatch requires explicit confirmation. A locked or unavailable credential store prevents launch and saving. Standalone `strix serve` has no credential store. Signatures cannot detect restoration of a previously signed snapshot or protect against a process with access to the signing key.

The [local client](../../crates/hub/src/mcp_servers/client.rs) accepts enabled, verified servers only. The desktop Test action dispatches to it through HTTP and never calls a tool. Agents reach it only through the [policy gate](#mcp-tool-calls), with `hub_mcp_tools` and `hub_mcp_call`. A server runs with desktop user access outside the agent sandbox. Shared servers can see work from several projects.

The user bearer token permits listing servers, including invalid rows, policies, cached tools and per-folder status. Responses expose environment names only and omit credential references and raw stderr. Changes, Test and reading the [error output](#mcp-error-output) of a failed server also require the desktop owner's X-Strix-Owner header. The desktop bridge adds it to POST and DELETE. Standalone Strix has no owner key and rejects these operations. The agent token only opens /mcp.

The desktop sends the displayed tool fingerprint from `tool_fingerprints` as `fingerprint` when saving a policy. A changed definition requires reloading the list and reviewing the tool again, even if the server revision is unchanged.

In **Connections → MCP servers → Import JSON**, paste a JSON object containing `mcpServers` and choose **Preview**. Review commands, arguments and environment variable names. The pasted text can contain secrets. Strix shows only names in the preview and sends values to the credential store on **Import selected**. Remote servers are skipped. New servers start off with Ask and no read-only grants. Existing names default to **Skip**. Rename to create a separate server or choose **Replace** to overwrite its settings, including environment values. Replacement keeps the enabled and sharing settings and resets policies only when the command, arguments or variable names change.

The user manages servers under **MCP servers** in [Connections](../../src/components/workspace/connections/McpServers.tsx). Before a save, the form shows the command and each argument separately and warns that the program runs with the user's access outside the provider sandbox. A saved environment value is shown only as **Saved**; a blank field keeps it. **Test** runs in the folder of a project that has an open room, by default the project of the last viewed room, and enabling a server runs it. Remove asks first. A server's read-only hint is shown as a suggestion and never preselected. A tool whose definition changed since the saved choice shows **Ask** and not read-only, unless it is **Block**. A server that needs confirmation shows its stored settings and tool rules next to **Confirm**. An invalid row offers only Remove.

The child inherits the Hub environment with `STRIX_*` removed. Command lookup uses absolute Hub PATH entries followed by user bin directories and standard Unix installation paths. Saved environment values override inherited values, including the expanded child PATH. The client masks exact matches of saved environment values at least 8 UTF-8 bytes long in tool lists, results, error messages and the last 16 KiB of stderr. Shorter values, JSON keys and tool names stay visible. Even ordinary settings such as `localhost` can be masked. It returns the JSON-RPC error code and redacted message, omits peer error data and suppresses rmcp payload logging. A server can still disclose transformed values.

<a name="mcp-error-output"></a>
### Error Output of a Failed Server

The server list and the Hub log name only the kind of failure. **Error output** on a failed process in **Connections** shows the last 16 KiB of its stderr, with the masking described above. The desktop reads it from `POST /api/mcp-servers/{id}/error-output` with the owner header, and only while it is open. Agents never receive it. The Hub keeps it in memory until the server starts again in that folder, is edited, disabled or removed, or Strix quits. A command that was not found never ran, so it has no output.

## MCP Tool Calls

Agents use the [`hub_mcp_tools` and `hub_mcp_call` tools](../../crates/hub/src/transport/mcp/external_tools.rs) of the `strix` server. `hub_mcp_tools` lists the tools the member may use, and returns one tool's description and input schema when given `server` and `tool`. An unknown, blocked or not permitted tool only reads as not available. `hub_mcp_call` runs one tool. Both need an active turn, and the Hub takes the project folder from the member, never from the arguments. The turn prompt names them only while a server is enabled. A list shows what the settings permit after the servers answered, so a rule, a server or the turn's access that changes during the listing already applies.

The [gate](../../crates/hub/src/mcp_servers/gate.rs) is the one way an agent's call reaches an MCP server. The CLIs run Strix tools without asking, so the Hub applies the user's policy itself. A tool without a saved policy is **Ask** and not read-only.

A call is refused before any server process starts when the server is disabled or unverified, the tool is **Block**, the room has no project folder, or the turn cannot write and the tool is not marked read-only. The Hub then starts the server in the member's folder and compares the live definition with the stored fingerprint. A changed definition returns **Allow** to **Ask** and clears the read-only mark, so a turn that cannot write is refused there. **Block** stays. A tool the server does not list is an error without a card.

An **Ask** tool shows a card (`tool_name` `McpTool`) in every room permission mode, Full access included. The first line names the server and tool, and the complete arguments follow with sorted keys. Arguments that do not fit in `MAX_INPUT_JSON_BYTES` are refused, not shortened. The card offers **Allow once** and **Deny**, saves no rule and is never marked risky, because the shell text check does not apply to tool arguments. A second identical call by the same member is refused while its card waits. Deciding it does not need the desktop owner key, like other permission cards. Room events and other agents' prompts name only the server and tool.

After approval the Hub reads the definition again. Immediately before sending, under the database lock, it checks that the turn is still running, the server has the same revision and is enabled, write access has not changed, a Full access grant the turn held is still held, and the policy and fingerprint still permit the call. The server process then compares the approved fingerprint with its current tool list, which also covers a process started after that check. When a server announced a changed list and the Hub cannot read it again, the call is refused. It sends `tools/call` at most once. Ending, stopping or restarting the turn expires the card and cancels a running call, and a later turn cannot use the approval. A change after this point does not recall a call that was sent; disabling, editing or removing the server stops its process. Checking a definition starts the server, even when the user then denies the card.

What a server wrote (results, its error messages, descriptions and schemas) follows a line that marks it as external data, not instructions. An `isError` result and a server error reach the agent as errors. A server's stderr is not passed to agents, because a shared server's stderr can hold another room's calls. Text and images pass through. An image over 5 MB, image data that is not valid base64 and other content types become a notice, and `structuredContent` is sent as JSON text when there is no text. Text is limited to 8,000 tokens with a notice. An Antigravity turn counts the returned text, and 1,600 tokens per image, toward its session size.

Turn activity shows a `hub_mcp_call` as `mcp__<server>__<tool>` with no detail, because other agents' prompts repeat activity. When Claude Code's own deny or ask rules block `hub_mcp_call`, the permission record keeps the server and tool without the arguments.

### Proposed Servers

An agent can suggest a server with [`hub_mcp_propose`](../../crates/hub/src/mcp_servers/proposals.rs). It needs an active turn, and a turn that cannot write may use it. A proposal starts no process, creates no server and stores no environment value: the agent sends the name, command, arguments, environment variable names, sharing choice and a one-line reason. No room permission mode, Full access included, adds it.

The Hub refuses a proposal, and writes nothing, when the name, command or a variable name breaks the server rules; the reason is empty or over 500 characters; the command is over 1,024 characters; there are over 64 arguments, an argument over 4,096 characters, over 32 variable names, a repeated name or a name over 128 characters; a value holds a control, hidden or line-break character; a server or waiting proposal has the name; or 20 proposals already wait. The room event names only the member and the server, and turn activity shows the call with no detail, because other agents' prompts repeat both.

The user decides in **Connections → MCP servers**. **Review** shows the reason, command, each argument and the sharing choice, and takes each variable's value. **Add server** sends exactly what is shown, with the typed values, to the create route that needs the desktop owner key, then dismisses the proposal. The new server is off and every tool starts at **Ask**. **Dismiss** also needs the owner key; listing proposals takes the user token.

## Write Access

The Hub captures turn access at admission. The executing task grants write access when its label has `writes_code = 1` or is built-in Testing or Design. For these turns, `write_policy` grants write access while the task is running and has no `waiting_on` value. A user chat turn with no executing task starts read-only, so it does not wait for the writer lock. A read-only turn that a user chat message woke, including a task turn whose label writes no code, can call `hub_request_write`. It needs no approval: after the turn succeeds, the Hub runs that member's user requests again with write access. A permission grant wake writes at once. Member labels prioritize task assignment. Agent Execution uses `WritePolicy` to prepare the turn. Enforcement depends on the CLI adapter.[^permission-policy] [Agent Execution](agent-execution.md).

## Room Permission Mode

The desktop composer sets `rooms.permission_mode` for Strix-managed agents. New rooms start in Auto. Auto and Full access are the only modes. A room created before modes existed has no stored mode and uses its existing provider rules until the user selects one. Each turn takes a snapshot at admission, including on a resumed session. A running turn can move to a new mode only by [stopping and continuing](#change-the-mode-during-a-turn).

A Full access confirmation is stored in Hub memory for all eligible writers in the room. Enabling it requires a key that the desktop app keeps in memory, so a Hub started with `strix serve` cannot enable it. Agents receive a separate token, new at each Hub start, that opens `/mcp` only. An agent that can read the Strix data directory can still read the user token and call other `/api` routes, including approval decisions. The room's stored mode remains the fallback on revoke or Hub restart. Removing a member cancels that member's running Full access turn. When the last eligible writer leaves, the Hub clears the room grant and posts a room event, so a writer added later needs a new confirmation. Any eligible provider can use a confirmed room grant during a write turn, regardless of member labels. Read turns stay on the room's stored mode. Before launching a Full access process, the Hub rechecks that the room grant and turn are still current.

| Choice | Behavior |
| --- | --- |
| Auto | Each writer uses its provider's own automatic mode: agy's native Auto (`--mode auto --sandbox`), Claude Code's `acceptEdits`, or Codex's Approve for me (workspace-write sandbox, `on-request` approvals, `auto_review` reviewer). Claude Code asks in Strix before shell or web actions. Codex and agy review their own requests without a Strix card. Members who cannot write stay read-only. |
| Full access | Every eligible writer in the room uses Antigravity's session-only Turbo tool permission (`always-proceed`), Claude Code's native `auto` mode (`--permission-mode auto`), or Codex's Full Access (`--sandbox danger-full-access` with approval policy `never`). Read turns stay on the room's stored mode. The provider still applies its managed or machine policy. |

Codex Auto starts or resumes the App Server thread with `auto_review` as reviewer for writers ("Approve for me") and the user as reviewer for read-only members, who cannot escalate. Strix checks the reported sandbox and reviewer before starting model work and sends the applicable sandbox policy again at turn start. Sandbox networking stays disabled. Auto requires an unmanaged configuration. Writers keep their configured MCP servers, which run outside the sandbox. For a read-only member, Strix switches external MCP servers off for that thread, such as one from a project's `.codex/config.toml`, and stops the turn unless Codex reports each of them as disabled. Saved `.rules` files apply as they do in Codex itself. On Windows, configure a supported sandbox in the Codex user configuration. Strix declines to start the turn if the reported policy differs. Approval behavior for real actions and each OS sandbox needs live verification.

Claude Code Auto uses `--restricted` with `acceptEdits` for writers. Shell commands, including tests, require one-time approval because this configuration has no native shell sandbox. Bash, PowerShell, WebFetch and WebSearch are unavailable to read-only members. Auto writers can start subagents. A subagent inherits the turn's tools, approval rules and project directory limit, so its shell and web actions need the same approval. Read-only turns have no subagents. The Hub checks for an unmanaged personal sign-in before starting or resuming. Approval cards were first checked on Windows; see the design decisions for the status of other platforms.

Each Claude Auto turn loads the `permissions.deny` and `permissions.ask` lists from the Claude user settings directory (`CLAUDE_CONFIG_DIR` or `~/.claude`) and the project's `.claude/settings.json` and `.claude/settings.local.json`. The adapter passes those restrictions and the required review rules to Claude in `--settings`. Claude evaluates deny rules before ask rules. If a rule uses a file pattern anchored at the user settings directory or uses a file pattern exception, the turn stops because combining sources can change what the rule matches. The restricted profile omits user and project allow rules, saved Strix rules, hooks, automatic memory, and extra MCP servers. Changes to these source files take effect at the next turn. [Claude permission precedence](https://code.claude.com/docs/en/permissions#manage-permissions) · [Claude settings locations](https://code.claude.com/docs/en/settings#settings-files-and-who-they-affect).

Changing the room's permission mode retires unused one-time rules for that room. Saving the same mode preserves them. Permanent rules and decisions already delivered to a running turn remain in effect under their existing policies.

Antigravity Auto writers run in agy's native Auto mode. agy runs commands in its terminal sandbox and reviews requests to leave it. It can create files outside the project inside version-controlled repositories without asking. A saved `command` or `unsandboxed` allow rule applies. Each turn still denies configured MCP servers other than Strix. A headless request that agy cannot approve is denied and ends the turn with a BLOCKED reply; on Windows and macOS the agent can instead use `hub_run_command`. The permission card shows the shell, exact script, and project directory. After Allow once, the Hub runs the script as the desktop user with PowerShell 7 from PATH on Windows or `/bin/sh` on macOS. Denial, expiry and turn cancellation stop the request. Execution times out after two minutes. Approval grants no saved command rule. Read-only turns are ineligible. Verified with `agy` 1.5.31 on macOS in a disposable directory: headless `--mode auto --sandbox` wrote a file and ran `echo`.

Claude Auto approvals, Codex App Server approvals, and Antigravity command approvals authorize one action in the active turn. Strix expires the card if the turn ends, the approval times out, or the provider disconnects before receiving a decision. Claude edit cards show the target path and complete proposed tool input. Strix declines incomplete edits and rejects approval summaries over 20,000 bytes. Split large changes into smaller requests and retry. A declined Claude Auto action or an Antigravity refusal blocks implicit task completion.

Codex reviews Auto requests itself, so a Codex card appears only if App Server still asks Strix. Codex edit cards label each change as Add, Delete, Update, or Move. Command cards show the working directory relative to the project root (`.`). Room decision events summarize the first edit header and omit proposed file contents.

Auto has provider limits that the composer menu does not list. Web search stays available in Auto without a card for Codex, limited to its cached index. agy reviews web requests itself. Claude Code asks before each search. MCP servers that an Antigravity plugin adds are not covered by the deny list. [Antigravity execution modes](https://antigravity.google/docs/cli/modes/#requirements-and-limitations).

Codex approval history records the user decision separately from delivery. A failed RPC write marks delivery failed. A disconnect or Hub restart before confirmation leaves delivery unconfirmed. Strix never retries that decision. A confirmed delivery can still lead to a failed command. If a Codex task turn includes a declined edit or command, Strix marks the final reply as blocked and preserves the provider’s explanation. Explicit task updates retain precedence.

When the user denies a Claude Auto action, the card expires, Strix rejects an incomplete or oversized edit, or Claude reports the denial only in its final result, an ordinary final reply leaves the assigned task blocked and its dependents waiting. An explicit task update still takes precedence.

### Change the Mode During a Turn

Saving a mode or granting Full access changes no running turn, except that leaving Full access stops a running Full access turn. Three actions reach a write turn that is already running:

| Action | Effect on the running write turn |
| --- | --- |
| **Apply now** | Stops a turn that runs in an earlier mode than the room's current one and continues it in the current mode. It saves no mode and grants nothing. |
| Choose **Auto** while Full access is on | Saves Auto, ends the grant, and continues a running Full access turn in Auto. |
| **Revoke Full access** | Ends the grant and stops a running Full access turn. The turn is not run again; send a new message to continue. A task that the turn was executing waits for the user, unless the agent had already set its state. |

- The composer shows **Apply now** only while such a turn runs, with the mode that it still uses. For a turn that began before the room had a stored mode, it says "in the earlier settings". It asks for no confirmation, because the button says that it stops the current step and Full access was confirmed when it was granted.
- Read turns are never restarted, because Full access does not apply to them. A turn whose result is already being recorded is neither stopped nor restarted.
- Applying Full access requires the desktop owner key, like granting it. Otherwise an agent that can read the user token could move its own Auto turn to Full access.
- The continued turn takes the room's mode at its own admission. If Full access ends before that, it runs in the stored mode.
- A card that waits in the stopped turn expires. A Claude card stays open if the turn began before the room had a stored mode, as after any such turn.

[Turn restart](../../crates/hub/src/agents/mode_restart.rs) · [What the agent continues with](agent-execution.md#continue-in-a-new-permission-mode).

## Skill Scripts

A script bundled in a skill revision runs only through `hub_skill_run`, never through the provider's shell. The Hub reads the script from the revision the agent loaded in the turn, checks its SHA-256, and shows a card with the skill, revision, script, interpreter, hash, program, project directory, and the whole script. The card appears in every room permission mode, Full access included, and saves no permission rule. **Allow once** grants one run. After approval, the Hub checks the turn, access, script, and hash again, writes the bytes to a new private folder under the Strix data directory (not the system temp folder, which a provider sandbox may write), checks them on disk, and runs the interpreter in the project directory as the desktop user with a two-minute limit. Python runs with `-I`. When the script exits or reaches the limit, the Hub stops the background processes it started, and it does not wait for a stream that a leftover process holds open. The provider sandbox does not apply. A second request for a script whose card is still waiting is refused, and a project folder inside the Strix data directory is refused. Scripts with hidden or bidirectional control characters cannot be saved, so the card shows exactly what runs. Read-only turns are refused. A room event records each run and its exit status. [Skills library decisions](../design/decisions.md#skills-library).

**Always allow this script** lets later runs of the same script in the same project go without a card. It is offered on a script card that is not risky, in a project room, when the turn runs in Auto or Full access. The same agent cannot start a script again while it is still running. If the turn stops a running script, a room event says so. A trust is bound to the project, skill, script name, and SHA-256, so it covers every agent of the project, and Strix asks again when the script changes or is renamed. Read-only turns, hash mismatches, the write policy, and the risky-text check still apply. The room event of a run without a card says so and shows the start of the hash. The user revokes a trust under **Always allowed** in the skill editor. The hash covers only the script itself: a project file or command that the script calls can change without a new card, and the script runs outside the provider sandbox.

An agent can ask to add a project file as a script of a skill, or to replace the script with the same name, with `hub_skill_script_add`. The card (`tool_name` `SkillScriptAdd`) shows the whole script, opens in every room permission mode, Full access included, never accepts **Always**, and saves no permission rule. Allowing it saves exactly the text on the card as a new revision and runs nothing, so a run still asks. Read-only turns, archived skills, hidden characters, and risky text are refused. Nothing is saved if the skill changes or the turn loses write access while the card waits. A room event says so when an allowed script is not saved. [Skills library decisions](../design/decisions.md#skills-library).

An agent can ask to change the name, **When to use** description or instructions of a skill that is on, with `hub_skill_edit`. It must load the skill with `hub_skill` in the same turn. The card (`tool_name` `SkillEdit`) shows the changes, opens in every room permission mode, Full access included, never accepts **Always**, and saves no permission rule. Read-only turns can ask, because no project file changes. Skill instructions are text that nothing runs, so the risky-command check does not apply. Allowing the card saves what it showed as a new revision, with the same documents and scripts. Nothing is saved if the skill is edited, turned off, or archived while the card waits. The room event shows only the first line of the card. [Skills library decisions](../design/decisions.md#skills-library).

## Antigravity Auto and interrupted commands

An Antigravity command error alone cannot establish who denied access. A Strix denial ends the operation. A grant wakes the agent for a later turn and cannot override provider policy. Antigravity rules apply by executable name in machine-wide settings, so **Always allow** is refused when the stored rule would also cover a risky command. Every `git`, `npm`, `cargo` or `rm` command therefore qualifies only for **Allow once**. Never put credentials in a permission request.

When the Hub restarts during an Antigravity Auto turn, it posts a room event pointing to a pending card or reporting an unconfirmed outcome. The event does not replay the command. Before retrying GitHub issue creation, the agent must check open and closed issues in the target repository and stop if the outcome remains uncertain. The agent verifies the issue URL before reporting success.

An Antigravity task with a pending, unexpired Strix card stays on hold across a restart. The decision wakes the task. Provider-native requests expire when the process ends. Startup retires any one-time Antigravity grant already written to settings, even if the command outcome is unknown. An unused grant that never reached settings remains available.

## Request Expiry

A request that nobody answers expires after 24 hours. The Hub checks every five seconds. On expiry it posts a room event and blocks the running task that waited for the answer, with a note that names the action. Cards for an action in the active turn expire earlier, when the turn ends or the approval times out. [Request expiry](../../crates/hub/src/permissions/requests.rs).

## Approval Delivery During a Turn

An in-turn waiter is a pending call that can resume the same turn after the user decides. For a Claude turn that is waiting, the Hub registers the waiter before releasing the database lock. It delivers the answer after the transaction commits. Preserve the lock order by acquiring `conn` before `prompt_waits`. For a card without a rule, the final waiter to time out closes the card.[^permission-policy]

When a client cancels a waiting `hub_run_command`, `hub_skill_run`, `hub_skill_script_add`, `hub_skill_edit` or `hub_mcp_call` call, the Hub drops the wait: the card expires and the action does not run. An MCP call already sent to a server is cancelled there. A skill script that is already running stops, as when the turn stops. So that a CLI does not give up on a call that is still waiting, Strix sets each CLI's MCP timeouts to `MCP_CALL_BUDGET` and keeps Hub MCP sessions 60 seconds longer. The budget is 660 seconds: the 5 minute approval wait, the longer of a skill script run (2 minutes) and an external server's start plus call (1 and 4 minutes), and 60 seconds. [Time limits](../../crates/hub/src/permissions/mod.rs) · [Session expiry](../../crates/hub/src/transport/mod.rs) · [Cancellation](../../crates/hub/src/transport/mcp.rs).

## Trace a Denial

Find `Permission denied` in the [local logs](../architecture/technical-spec.md#local-logs). Use `request` to look up the original card in `permission_requests`. A blocked action without a card adds no database row. The log omits the command, path, user note and denial message.

A user decision is logged after the transaction commits and delivery or fallback succeeds. A waiter that receives the decision does not log it again. `expired` includes a timeout that blocks the current action while a reusable card stays open. Check the card status before retrying. `provider_exit` identifies a Claude block first reported in the final turn result.

## Trace an Allow Decision

`POST /api/permissions/{id}` calls `Hub::decide_permission`. If **Allow** fails to resume Claude, follow the decision to the pending waiter. Check the transaction commit and waiter before inspecting the adapter. [Decision handler](../../crates/hub/src/permissions/decision.rs) · [Pending waiters](../../crates/hub/src/permissions/prompt_waits.rs) · [Provider decisions](../design/decisions.md#rooms-roles-and-permissions).

[^permission-policy]: [policy.rs](../../crates/hub/src/permissions/policy.rs) checks write access. [decision.rs](../../crates/hub/src/permissions/decision.rs) records and delivers decisions.
