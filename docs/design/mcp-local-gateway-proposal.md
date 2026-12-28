---
type: Design
title: Local MCP Gateway Proposal
description: Let the Hub connect to local stdio MCP servers and offer their tools to every provider behind one permission policy.
tags: [mcp, permissions, secrets, agents, connections]
status: draft
---

# Local MCP Gateway Proposal

Facts come from `main` at `1e52704`. Revised after reviews by Antigravity and Codex. The user approved the use cases and Q1 to Q10 on 2026-12-26. "Yes" under Verified means read in the source, not run. Tracked in Epic [#15](https://github.com/startfirstbyte/strix-hub/issues/15) (#17 to #24).

## Request

> Let start #15

Servers the user named:

> Elevelab MCP, Blender MCP and other my mcp server...

From the Epic: users add a local MCP server once in **Connections**, and Claude Code, Codex, and Antigravity agents use it from any room, including rooms in Auto.

## Goals and Non-Goals

| Goal | Non-goal |
| --- | --- |
| Local stdio servers, tools only | Remote servers, OAuth, per-room selection ([#16](https://github.com/startfirstbyte/strix-hub/issues/16)) |
| One Allow, Ask, or Block policy per tool, enforced by the Hub | Changing how a CLI handles servers from its own configuration |
| Claude Code, Codex, standard Antigravity sessions | Isolated Antigravity sessions on Windows, answer runs |
| Secrets in the OS credential store | Resources, prompts, sampling, elicitation |

## Target Servers

Read from each project's README and source on 2026-12-26. Not run.

| Server | Run as | What it needs from the gateway |
| --- | --- | --- |
| [Blender](https://github.com/ahujasid/blender-mcp) | `uvx mcp-for-blender`, with Blender and its add-on running | One copy at a time. Viewport screenshots are images. Calls can wait up to 180 s. `execute_blender_code` runs any Python with the user's access |
| [ElevenLabs](https://github.com/elevenlabs/elevenlabs-mcp) | `uvx elevenlabs-mcp` with `ELEVENLABS_API_KEY` | Audio is saved to disk (default `~/Desktop`) and returned as a path. Some calls are slow and use paid credits. The README says this local server is deprecated for a hosted one with OAuth, which is [#16](https://github.com/startfirstbyte/strix-hub/issues/16) |
| codegraph | `codegraph serve --mcp` | One copy per project folder |

## Use Cases

| Actor | Who |
| --- | --- |
| User | The person using the Strix desktop app |
| Agent | Claude Code, Codex, or Antigravity in a room turn. A **writer** may change files; a **read-only** agent may not |
| Server | A local MCP program, such as codegraph |

```mermaid
flowchart LR
    User((User))
    Agent((Agent))
    subgraph Strix
        UC1([UC1 Add a server])
        UC2([UC2 Import from JSON])
        UC3([UC3 Test a server])
        UC4([UC4 Set tool permissions])
        UC5([UC5 Change or remove a server])
        UC6([UC6 Approve a tool call])
        UC7([UC7 List tools])
        UC8([UC8 Call a tool])
    end
    Server[(Server)]
    User --- UC1 & UC2 & UC3 & UC4 & UC5 & UC6
    Agent --- UC7 & UC8
    UC3 & UC7 & UC8 --- Server
    UC8 -. "policy is Ask" .-> UC6
```

The user's use cases need the desktop app, except UC6. A Hub started with `strix serve` lists servers and refuses changes.

### Example: Claude answers a code question with codegraph

1. In **Connections**, the user adds a server named `codegraph` with command `codegraph` and arguments `serve --mcp`, then enables it.
2. The user selects **Test** and picks a project that has a `.codegraph/` index. Strix lists the server's tools.
3. The user sets `codegraph_explore` to **Allow** and marks it read-only.
4. In a room for that project, the user asks: "Where is the approval card created?"
5. Claude calls `hub_mcp_tools`, then `hub_mcp_call` with `codegraph_explore`.
6. The Hub checks the policy, starts codegraph in the room's folder, and calls the tool.
7. Claude answers from the result. Turn activity shows `codegraph` and the tool name.

With **Ask** instead of **Allow**, step 6 first shows a card. The tool runs only after **Allow once**.

### User Use Cases

| ID | Goal | Main flow | When it goes differently | Issues |
| --- | --- | --- | --- | --- |
| UC1 | Add a server | Enter name, command, arguments, and environment values. Choose one copy per project (default) or one shared copy. Review the exact command and the warning that it runs with your access outside the sandbox. Save, then enable | Name `strix` or already used: rejected. Credential store locked or missing: the secret is not saved | #17, #19, #22 |
| UC2 | Import from JSON | Paste an `mcpServers` block, review each command, choose servers, confirm | Invalid JSON: error, text kept. URL entry or unknown field: listed as not imported. Name already used: skip, rename, or replace. Approval settings are ignored | #23 |
| UC3 | Test a server | Pick a project. Strix starts the server, lists its tools, and stops it. No tool is called | No project: **Test** is disabled. Start fails: the error is shown, then edit and retry | #18, #19, #22 |
| UC4 | Set tool permissions | For each tool choose **Allow**, **Ask**, or **Block**, and whether it is read-only | A new tool starts at **Ask**, not read-only. The server's read-only hint is only a suggestion. A changed tool returns to **Ask**, unless it is **Block** | #20, #22 |
| UC5 | Change or remove a server | Edit, enable, disable, or remove. Removing asks for confirmation and deletes the secrets | New command, arguments, or environment names: tool permissions reset. Disable or remove: the running process stops. Edited outside Strix: confirm it again | #19, #22 |
| UC6 | Approve a tool call | A card shows server, tool, and all arguments. Choose **Allow once** or **Deny** | No answer in 5 minutes, or the turn ends: the tool does not run. Anything changed while waiting: the tool does not run | #20 |

### Agent Use Cases

| ID | Goal | Main flow | When it goes differently | Issues |
| --- | --- | --- | --- | --- |
| UC7 | List tools | `hub_mcp_tools` returns the tools this agent may use, with input schemas on request | Blocked tools are hidden. A read-only agent sees only read-only tools. A failed server gives one error line; the others still answer | #21 |
| UC8 | Call a tool | `hub_mcp_call` with server, tool, and arguments. The Hub checks the policy, calls once, and returns the result marked as outside data | **Block**: refused without starting the server. Read-only agent and unmarked tool: refused. **Ask**: UC6 first. Server crashes: error, no automatic retry. Long result: shortened with a notice. Image result: shown to the agent. Other non-text result: a notice names the type | #18, #20, #21 |

Quitting Strix stops every server process. If the Hub process is killed on macOS or Linux, a server can stay running (C12).

## Current Rules

| ID | Rule | Source | Verified |
| --- | --- | --- | --- |
| C1 | The Hub is an MCP server only. `rmcp`'s `client` feature is a development dependency. | [`Cargo.toml`](../../crates/hub/Cargo.toml) | yes |
| C2 | Claude turns load only the Strix server (`--strict-mcp-config`). | [`claude.rs`](../../crates/hub/src/agents/providers/claude.rs) | yes |
| C3 | Codex writers keep their configured servers. A restricted read-only turn fails if an external server is enabled. | [`validate_restricted_profile`](../../crates/hub/src/agents/providers/codex.rs) | yes |
| C4 | Antigravity Auto turns deny every configured server except `strix`. | [`external_mcp_denies`](../../crates/hub/src/agents/providers/antigravity.rs) | yes |
| C5 | Strix sets `MCP_CALL_BUDGET` (5 min approval wait, script timeout, 60 s) as the MCP timeout for Claude (whole call and silent call), Codex, and `agy`, and keeps Hub sessions 60 s longer. Before 2026-12-27 silent calls were cut earlier. See [Measured Call Limits](#measured-call-limits). | [`permissions/mod.rs`](../../crates/hub/src/permissions/mod.rs), [`claude.rs`](../../crates/hub/src/agents/providers/claude.rs), [`codex.rs`](../../crates/hub/src/agents/providers/codex.rs), [`agy_config.rs`](../../crates/hub/src/agents/agy_config.rs), [`transport/mod.rs`](../../crates/hub/src/transport/mod.rs) | Measured on Linux with a test server. **Unverified** on the Hub's own endpoint, macOS, and Windows |
| C6 | An in-turn approval pauses the Hub's turn clock. `agy` also gets `--print-timeout`, which the Hub cannot pause. With `--print-timeout 3600s`, a 600 s call finished. | [`prompt_waits.rs`](../../crates/hub/src/permissions/prompt_waits.rs), [`antigravity.rs`](../../crates/hub/src/agents/providers/antigravity.rs) | Measured for a wait that ends inside the print timeout. **Unverified** when a wait crosses it |
| C7 | A live approval is eligible in Auto only (Claude, Codex, `AntigravityCommand`). Skill script cards are eligible in every mode. | [`begin_live_approval`](../../crates/hub/src/permissions/live.rs) | yes |
| C8 | A provider approval accepts **Once** or **Deny**, only while its waiter is live. **Always** is for skill scripts. | [`decide_provider_action`](../../crates/hub/src/permissions/decision.rs) | yes |
| C9 | A live approval refuses a summary over `MAX_INPUT_JSON_BYTES` (20,000 bytes). | [`live.rs`](../../crates/hub/src/permissions/live.rs) | yes |
| C10 | The owner key exists only in the desktop app's memory. `strix serve` has none. | [`is_owner_key`](../../crates/hub/src/permissions/full_access.rs) | yes |
| C11 | An agent that can read the data directory can read the user token and call `/api`, including approval decisions. | [Permissions](../domain/permissions.md) | yes (documented limit) |
| C12 | On Unix, a killed Hub leaves process trees running. | [`proctree.rs`](../../crates/hub/src/agents/proctree.rs) | yes |
| C13 | Approving a provider card is refused when it is marked dangerous (a shell-text check) or the member is read-only for writing. | [`decide_provider_action`](../../crates/hub/src/permissions/decision.rs), [`live.rs`](../../crates/hub/src/permissions/live.rs) | yes |
| C14 | A decision copies the card's command into a room event. An approved card from Codex is marked `sending` until the provider path confirms it. | [`decision.rs`](../../crates/hub/src/permissions/decision.rs) | yes |
| C15 | The writer lock covers one room, and other rooms only when they share a Git working tree. | [`writer_lock_holder`](../../crates/hub/src/agents/scheduler.rs) | yes |
| C16 | A skill script run is bound to its turn's cancel and exit tokens. | [`while_turn_lasts`](../../crates/hub/src/skills/run.rs) | yes |
| C17 | The card's command box has no height limit. | [`chat.css`](../../src/styles/chat.css) | yes |

### Measured Call Limits

Measured 2026-12-27 on Ubuntu 26.04.1 LTS (Linux 7.0.0-56-generic). A test server used `rmcp` 3.12 with the same session defaults as the Hub. It had one tool that waits and then answers. Each CLI got Strix's timeout flags, with 660 s in place of `MCP_CALL_BUDGET`. Each case ran once. No CLI retried.

| CLI | 310 s | 600 s | Stopped by | 600 s passed with |
| --- | --- | --- | --- | --- |
| Claude Code 2.1.358 | Failed at 300 s | Failed at 300 s | Claude's idle limit for a call with no response or progress | Session expiry off, `CLAUDE_CODE_MCP_TOOL_IDLE_TIMEOUT=660000` |
| Codex 0.180.0 (`codex exec`) | No answer; gave up at 660 s | No answer; gave up at 660 s | The server ended the session at 305 s | Session expiry off |
| `agy` 1.6.4 | Failed at 180 s | Failed at 180 s | `agy`'s default limit per call | Session expiry off, `"timeoutSeconds": 660` in the server entry |

With session expiry off and a progress update every 30 s, Claude got a 310 s result without the idle setting. `agy` still failed at 180 s. All three CLIs sent a progress token.

Not measured:

- The Hub's own endpoint, macOS, and Windows.
- The Codex app-server path that read-only reviews use.
- Claude's `--permission-prompt-tool` call. It is assumed to follow the same limits as other calls.

The table shows the settings before the fix. Strix now sets the limits in C5, and a cancelled `hub_run_command`, `hub_skill_run` or `hub_skill_script_add` call closes its card without running the action. Rechecked the same day with those values (480 s limits, session expiry 540 s): a 450 s call returned its result on all three CLIs.

## Writers of the Affected State

| State | Writers today | Added by this change |
| --- | --- | --- |
| `permission_requests` | `permissions/live.rs`, `permissions/decision.rs`, `permissions/requests.rs`, `hub/maintenance.rs` (age-based delete) | No new writer. MCP cards go through `live.rs`. |
| `mcp_servers`, `mcp_tool_policies`, `mcp_secret_garbage` (new) | None | One MCP storage module. Routes (#19) and the fingerprint reset (#20) call it, and it re-signs `mac` |
| Connection status (memory) | None | Connection manager (#18) only |

## Changes

| Rule | Becomes | Depends on the old rule |
| --- | --- | --- |
| C1 | The Hub is also an MCP client. `client` and `transport-child-process` are normal features. | Build size; test-only client code |
| C2, C3, C4 | **Unchanged.** External tools reach agents only through `hub_mcp_tools` and `hub_mcp_call` on the `strix` server. | A server configured in a CLI and also in Strix is reachable both ways in modes that already allow it |
| C5 | The budget becomes approval wait + the longer of the script timeout and MCP startup plus call timeout + 60 s. | Tests that assert the Codex `tool_timeout_sec` string |
| C7 | MCP tool cards are eligible in every mode, like skill script cards. | Full access currently shows no tool cards |
| C8, C9 | Unchanged. MCP cards offer **Allow once** and **Deny**. The summary is server and tool on the first line, then the complete arguments. | See C17 |
| C13 | MCP cards are never marked dangerous and are not refused for a read-only member. The read-only mark is checked again after approval. | Shell and edit cards keep both checks |
| C14 | Room events for MCP cards name only the server and tool. The Hub runs the call, so the card is never `sending`. | Timeline and card delivery states |
| None | `hub_mcp_call` returns MCP content blocks, so images reach the agent. Whether each CLI shows them is **Unverified** until #24 | The string-only tool helpers |
| C16 | An MCP call captures the same turn tokens when it starts and keeps them through the wait and the call. A later turn of the member cannot use an earlier approval. | |
| C17 | The command box scrolls, so **Allow once** and **Deny** stay visible. MCP cards show server, tool, arguments, and that the server runs outside the sandbox. | Other cards' layout |

### Data

Migration `051` adds three tables to existing databases; no existing row changes.

| Table | Columns |
| --- | --- |
| `mcp_servers` | `id`, `name` (unique, `[a-z0-9_-]{1,32}`, not `strix`), `command`, `args` (JSON), `env_names` (JSON), `shared`, `secret_rev`, `enabled`, `revision`, `tools`, `mac` |
| `mcp_tool_policies` | `server_id` (cascade), `tool`, `policy` (`allow`, `ask`, `block`), `read_only`, `fingerprint` |
| `mcp_secret_garbage` | `entry` (credential store entry that may need deletion) |

- `shared` runs one process for all projects, started in the user's home directory, for programs like Blender that allow one client. Otherwise there is one process per project folder. Rooms can then act on the same program at once; the writer lock does not cover its state.
- A tool without a row is **Ask** and not read-only.
- `fingerprint` is SHA-256 of the tool's name, description, and input schema as canonical JSON.
- `revision` rises when the command, arguments, environment, `shared`, or enabled state changes.
- Changing a server's command, arguments, or environment names deletes its policies, because it may now be a different program.
- `tools` is the last tool list the server returned, so Connections can show it without starting the server. It is a cache: calls always check the live definition.
- `mac` is an HMAC-SHA256 over the server row, except `tools` and `mac`, and all of its policy rows, with a key kept in the credential store. It detects edits to the command, the enabled state, and policies. It does not detect a restore of an older signed state, or stop a process that can also read the credential store.
- A missing signing key or a `mac` mismatch marks the server **needs confirmation**. Confirmation checks the digest of the reviewed settings and policies again in the write transaction. Malformed rows remain individually removable. A locked or missing credential store is a separate state, **credential store unavailable**. In both, the Hub does not start the server. A Hub without a credential store therefore runs no MCP server.

### Secrets

One credential store entry holds a server's environment values. Windows limits the JSON to 2,560 UTF-16 bytes. Larger saves fail before staging. Unchanged values keep the existing entry. Supplying every value repairs a missing or unreadable entry. `secret_rev` is its random name part, so two Strix data directories never share an entry. The Hub deletes only entries with the MCP server prefix.

| Step | Save or rotate | Delete |
| --- | --- | --- |
| 1 | Commit the new entry's name to `mcp_secret_garbage` | Delete the server row and record its entry as garbage, in one transaction |
| 2 | Write the new entry | Delete the entry |
| 3 | In one transaction, point the row at it, unrecord it, and record the old entry | Unrecord it |
| 4 | Delete the old entry and unrecord it | |

At startup the Hub deletes every recorded entry, so a failure between the two stores leaves either the old state or the new one.

The Hub guarantees only what it writes. The child gets the Hub's environment without `STRIX_*`, plus its own values. The Hub replaces exact matches of configured environment values at least 8 UTF-8 bytes long in stderr, error messages, tool lists and results. Shorter values, JSON keys and tool names stay visible. Long settings such as `localhost` can also be hidden. A server controls its output and can return a secret in another form.

### Call Flow

```text
hub_mcp_call
  -> capture the turn's cancel and exit tokens   no active turn: error
  -> server exists, enabled, mac matches         else error, no process
  -> policy is not Block                         else error, no process
  -> read turn requires the read-only mark       else error, no process
  -> connect (server, member folder or shared), list tools
  -> tool is listed                              else error
  -> definition matches fingerprint              else reset to Ask, clear mark;
                                                 a read turn is rejected here
  -> Ask: card, wait up to 5 min                 Deny or expiry: error
  -> commit point, under the database lock: tokens live, same revision,
     access, policy, fingerprint                 else error
  -> send tools/call once, redact, cap, label as external, note_served
```

`tools/call` is never sent before the commit point. Checking a definition starts the server, even if the user then denies the card. A change after the commit point does not recall the call; disabling, editing, or removing the server still stops its process.

The database lock is never held while connecting, waiting, or calling. Lock order stays `conn` then `prompt_waits`.

`hub_mcp_tools` starts enabled servers on demand and in parallel. It returns the tools of the servers that answered and one error line for each that did not.

**Test** starts the server, initializes, lists tools, and stops it. It never calls a tool, so it takes no writer lock.

Cancelling one call sends an MCP cancel for that request only. Other calls on the same process continue.

Two rooms that use the same folder outside Git can already write at the same time (C15). MCP calls add no lock there.

### Limits

| Limit | Value |
| --- | --- |
| Startup (start, initialize, list). A first `uvx` run downloads packages | 60 s |
| One call. Above Blender's 180 s | 4 min |
| Idle shutdown | 10 min |
| One image | 5 MB, then a notice |
| Result returned to the agent | 8,000 tokens, then a shortened notice |
| Kept server stderr | Last 16 KiB, never logged with arguments or secrets |

## Cases

| ID | Event | State before | Result | Test |
| --- | --- | --- | --- | --- |
| K1 | Call | No policy row | Card; tool not called before Allow once | `mcp_unknown_tool_asks` |
| K2 | Call | Block | Rejected, no process started | `mcp_blocked_tool_starts_nothing` |
| K3 | Call in a read turn | No read-only mark | Rejected, no process started | `mcp_read_turn_needs_mark` |
| K4 | Call in a read turn | Marked, Ask | Card | `mcp_read_turn_marked_tool_asks` |
| K5 | Allow once | Card open | Called once; the next call asks again | `mcp_allow_once_runs_once` |
| K6 | Deny or expiry | Card open | Error; tool not called | `mcp_deny_and_expiry_do_not_call` |
| K7 | Turn ends, fails, stops, or times out; member removed; room closed or deleted | Card open | Card expires; a late decision is refused; tool not called | `mcp_turn_end_expires_card` |
| K8 | Same events | Call running | Call is cancelled. The server may already have acted; no replay | `mcp_cancel_during_call` |
| K9 | Write access or labels changed, server disabled, edited or removed, policy set to Block, Full access revoked | Card open | Approval does not run the tool | `mcp_recheck_after_approval` |
| K10 | Definition changes | Allow or marked | Reset to Ask, mark cleared. Block stays Block | `mcp_changed_definition_asks` |
| K11 | Server missing or exits at startup | Stopped | Status `failed` with the last error; other servers work | `mcp_start_failure_is_isolated` |
| K12 | Server crashes | Call running | Error; the next call restarts it; no replay | `mcp_crash_no_replay` |
| K13 | Server disabled, edited, or removed | Call running | Process stopped, call returns an error | `mcp_disable_stops_call` |
| K14 | Hub restarts | Card open | Existing expiry of provider approvals applies; tool not called | `mcp_restart_expires_card` |
| K15 | Hub quits normally | Servers running | All process trees stopped | `mcp_shutdown_leaves_no_process` |
| K16 | Hub is killed | Servers running | Unix: processes may remain (C12). A server that exits when stdin closes stops | Documented limit |
| K17 | Tool call returns an MCP error | Running | Returned to the agent as an error | `mcp_tool_error_is_error` |
| K18 | Audio or embedded resource content | Running | Replaced by a notice naming the content type | `mcp_non_text_is_reported` |
| K19 | Credential store locked or missing | Save or start | Fails with a clear error; the value is written nowhere | `mcp_secret_store_unavailable` |
| K20 | Two rooms in different folders | Any | Separate processes, each in its own folder, unless the server is shared | `mcp_process_per_folder` |
| K21 | A second identical call while its card is open | Card open | Refused as already waiting | `mcp_duplicate_waiting_refused` |
| K22 | Command, enabled state, or policy edited outside the Hub | Stored | Server not started; user must confirm | `mcp_tampered_definition_not_started` |
| K23 | Allow once from a member without write access | Marked tool, card open | Called once | `mcp_read_turn_card_can_be_approved` |
| K24 | Arguments contain shell text such as `rm -rf` | Card open | **Allow once** is offered | `mcp_card_is_not_marked_dangerous` |
| K25 | Card decided | Card open | The room event has no arguments; no `sending` state | `mcp_event_has_no_arguments` |
| K26 | Definition changes on a marked tool in a read turn | Marked | Rejected, no card | `mcp_changed_tool_rejects_read_turn` |
| K27 | The turn ends and the member starts a new one before the decision | Card open | Old call never sent | `mcp_late_approval_after_restart` |
| K28 | Server edited just before dispatch | Approved | Revision differs; not sent | `mcp_edit_before_dispatch` |
| K29 | Tool not in `tools/list` | Any | Error, no card | `mcp_missing_tool_is_error` |
| K30 | One of two calls on a process is cancelled | Both running | The other completes | `mcp_cancel_leaves_other_calls` |
| K31 | Failure between database and credential store | Saving or deleting | Old or new state; startup removes leftovers | `mcp_secret_write_recovers` |
| K32 | Server echoes a secret | Running | Exact value replaced | `mcp_secret_is_redacted` |
| K33 | Two rooms call a shared server | Any | One process serves both | `mcp_shared_server_has_one_process` |
| K34 | Image result | Running | Passed to the agent as image content and counted toward session size; over 5 MB, a notice | `mcp_image_is_passed_through` |

Events crossed out:

| Event | Reason |
| --- | --- |
| User sends a message during a turn | Does not touch servers, policies, or the open card |
| Resume, Restart, Retry, Mark done, Cancel | They end or start turns; K7 and K8 cover the end |
| Provider usage limit | Ends the turn; K7 and K8 |
| No free turn slot | No turn, so no call |
| Low memory | Ends the turn as a failure; K7 and K8. Server processes are not turns |
| Another room writes the same folder | In a Git tree, a write turn holds the writer lock. Outside Git, see C15 |

## Invariants

| ID | Invariant | Test |
| --- | --- | --- |
| I1 | No tool is called unless its policy is Allow, or the user allowed that one call. | K1, K2, K5, K6 |
| I2 | A read turn calls only tools the user marked read-only. | K3, K4 |
| I3 | No agent token can add, change, or test a server, or change a policy. | `mcp_routes_require_owner_key` |
| I4 | The Hub keeps configured secrets out of the database, logs, API responses, cards and room events. For server output it redacts exact environment values of at least 8 bytes, except in JSON keys and tool names. | `mcp_secrets_never_leave_store`, K32 |
| I5 | The Hub starts only servers whose `mac` matches. | K22 |
| I6 | One approval causes at most one call, in the turn that asked. | K5, K12, K27 |
| I7 | A normal quit leaves no server process started by the Hub. | K15 |

I3 does not cover approval decisions: C11 still applies to MCP cards.

## Implementation Order

| Step | Issues | Notes |
| --- | --- | --- |
| 1 | #17 storage and secrets | Blocks all other steps |
| 2 | Timeout prototype for `agy`, Codex, Claude | From #20 and #24. Resolves C5 and C6 before the flow is fixed |
| 3 | #18 client, #19 routes, #20 policy | May run one after another in one working tree |
| 4 | #21 agent tools | Needs 18 and 20 |
| 5 | #22 Connections UI, then #23 import | |
| 6 | #24 real-provider verification and user guide | |

## Open Questions

| Question | Recommendation | Decides | Answer |
| --- | --- | --- | --- |
| Q1. Do Ask cards appear in Full access? | Yes. The policy belongs to the server, not the room | User | Accepted 2026-12-26 |
| Q2. Sign servers and policies with the `mac` above? | Yes | User | Accepted 2026-12-26 |
| Q3. Support Linux (Secret Service) with macOS and Windows? #17 and #24 name only macOS and Windows | Yes, you run Strix on Linux | User | Accepted 2026-12-26 |
| Q4. Room without a project folder | Refuse the call with an explanation | User | Accepted 2026-12-26 |
| Q5. Folder used by **Test** in Connections | The user picks a project, defaulting to the last used. With no project, **Test** is disabled with a hint | User | Accepted 2026-12-26 |
| Q6. Reset all policies when a server's command changes? | Yes | User | Accepted 2026-12-26 |
| Q7. Require the owner key to decide MCP cards too? | No. Keep the same rule as other cards and document C11 | User | Accepted 2026-12-26 |
| Q8. Results and limits: label results as external data, pass images, replace other non-text content, use the limits table | Accept | User | Accepted 2026-12-26 |
| Q9. After a restart, can Connections show and edit a server's tools before the server runs again? | Yes, save each server's last tool list | User | Accepted 2026-12-26 |
| Q10. Offer one shared copy of a server for all projects? | Yes, Blender needs it | User | Accepted 2026-12-26 |
| Q11. Change the timeouts before #20? See [Measured Call Limits](#measured-call-limits) | Yes, as a separate fix: keep Hub sessions longer than `MCP_CALL_BUDGET`, set Claude's idle limit and `agy`'s `timeoutSeconds` to the budget, and expire the card when its call is cancelled. The card flow itself stays | User | Accepted 2026-12-27 |
