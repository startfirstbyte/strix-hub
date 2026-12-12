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

| Choice | Behavior |
| --- | --- |
| Auto | Uses native Auto in Claude Code and standard Antigravity sessions and Codex's non-interactive sandbox policy. Isolated Antigravity sessions allow ordinary writes and block commands and deletions. Member write access determines whether the provider can edit project files. |
| Manual | Claude Code, Codex, and isolated Antigravity route eligible edits and shell requests through the existing approval cards. Claude project edits require a fresh decision even if a saved rule covers the file. Codex checks the policy reported by App Server before starting the turn. |
| Accept edits | Claude Code, Codex, and isolated Antigravity automatically permit eligible edits for writers and ask for commands that need approval. |
| Plan | All three adapters use read-only tool restrictions. Strix publishes the proposal as a chat reply. Task updates, attachments, and permission requests are blocked during the Plan turn. |

Codex App Server and isolated Antigravity approvals authorize one action in the active turn. Strix expires pending provider approvals when the turn ends or the provider disconnects before receiving a decision. An Antigravity refusal blocks the assigned task and keeps dependent tasks waiting.

The Auto option lists fallback behavior for the room's managed providers. When native Auto is unavailable, standard Antigravity sessions use Default and Claude Code uses Manual. The room's Auto selection remains available. [Antigravity execution modes](https://antigravity.google/docs/cli/modes/#requirements-and-limitations) · [Claude Code permission modes](https://code.claude.com/docs/en/permission-modes#eliminate-permission-prompts-with-auto-mode).

Antigravity requires Windows, PowerShell 7, and a dedicated AppContainer sign-in for Manual and Accept edits. From the repository root, run `pwsh -NoProfile -File scripts/antigravity-worker.ps1 -Login` and complete Google sign-in. Reopen the room to refresh the available modes. The first review turn starts a separate conversation and receives a fresh room briefing with recent discussion. Later turns, including Plan and Auto, resume that isolated conversation. The Hub handles individual file operations and PowerShell approval cards and records those actions in task activity. If the profile is unavailable, the menu explains the restriction.

Strix defers queued assignments at the start of a Plan turn and while the turn runs, including task retries. When the user leaves Plan, Strix also defers pending chat wakes. Deferred wakes persist across Hub restarts and agent mentions. The first user message in an execution mode releases them. Plan activity stays separate from task metrics.

## Approval Delivery During a Turn

An in-turn waiter is a pending call that can resume the same turn after the user decides. For a Claude turn that is waiting, the Hub registers the waiter before releasing the database lock. It delivers the answer after the transaction commits. Preserve the lock order by acquiring `conn` before `prompt_waits`. For a card without a rule, the final waiter to time out closes the card.[^permission-policy]

## Trace an Allow Decision

`POST /api/permissions/{id}` calls `Hub::decide_permission`. If **Allow** fails to resume Claude, follow the decision to the pending waiter. Check the transaction commit and waiter before inspecting the adapter. [Decision handler](../../crates/hub/src/permissions/mod.rs) · [Pending waiters](../../crates/hub/src/permissions/prompt_waits.rs) · [Provider decisions](../design/decisions.md#rooms-roles-and-permissions).

[^permission-policy]: [permissions/mod.rs](../../crates/hub/src/permissions/mod.rs) handles write policy and permission decisions.
