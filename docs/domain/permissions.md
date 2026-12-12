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
| Auto | Uses native Auto in Claude Code and Antigravity and Codex's non-interactive sandbox policy. Member write access determines whether the provider can edit project files. |
| Manual | Claude Code and Codex route eligible edits and shell requests through the existing approval cards. Codex checks the policy reported by App Server before starting the turn. |
| Accept edits | Claude Code and Codex automatically permit eligible edits for writers and ask for commands that need approval. |
| Plan | All three adapters use read-only tool restrictions. Strix publishes the proposal as a chat reply. Task updates, attachments, and permission requests are blocked during the Plan turn. |

Codex App Server approvals authorize one action in its active turn. Strix expires pending provider approvals when the turn ends. Antigravity ACP can edit workspace files without reporting an approval request, so the composer and Hub reject Manual and Accept edits for rooms with Antigravity.

When a Plan turn receives a queued assignment, Strix defers its wake. The deferred wake persists across Hub restarts. The next user message in execution mode reactivates the assignment once. Plan activity stays separate from task metrics.

## Approval Delivery During a Turn

An in-turn waiter is a pending call that can resume the same turn after the user decides. For a Claude turn that is waiting, the Hub registers the waiter before releasing the database lock. It delivers the answer after the transaction commits. Preserve the lock order by acquiring `conn` before `prompt_waits`. For a card without a rule, the final waiter to time out closes the card.[^permission-policy]

## Trace an Allow Decision

`POST /api/permissions/{id}` calls `Hub::decide_permission`. If **Allow** fails to resume Claude, follow the decision to the pending waiter. Check the transaction commit and waiter before inspecting the adapter. [Decision handler](../../crates/hub/src/permissions/mod.rs) · [Pending waiters](../../crates/hub/src/permissions/prompt_waits.rs) · [Provider decisions](../design/decisions.md#rooms-roles-and-permissions).

[^permission-policy]: [permissions/mod.rs](../../crates/hub/src/permissions/mod.rs) handles write policy and permission decisions.
