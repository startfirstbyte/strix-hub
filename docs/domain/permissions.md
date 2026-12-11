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

| Term | Meaning |
|---|---|
| Write Policy (`WritePolicy`) | The member's access to write files in the room. |
| Permission Request | A card that asks the user to decide whether an agent can perform an operation. |
| Approved Rule | A reusable permission within its approved scope, such as a project or role. |
| In-Turn Waiter | A pending call that can resume the same turn after the user decides. |

**Rules.** `write_policy` checks the `writes_code` label in `labels` rooms and `writer_member_id` in `roles` rooms. [Agent Execution](agent-execution.md) uses the policy when preparing a turn. Enforcement depends on the CLI adapter.[^permission-policy]

**Code path.** `POST /api/permissions/{id}` calls `Hub::decide_permission` in [permissions/mod.rs](../../crates/hub/src/permissions/mod.rs). For Claude waiting during a turn, the Hub registers the waiter before releasing the database lock and delivers the answer after the transaction commits. Preserve lock order `conn` → `prompt_waits`. For a card without a rule, the final waiter to time out closes the card.[^permission-policy]

**Example.** If **Allow** does not resume Claude, follow the decision from the API into [prompt_waits.rs](../../crates/hub/src/permissions/prompt_waits.rs). Check the commit and the pending waiter before inspecting the adapter. The [permission design decisions](../design/decisions.md#rooms-roles-and-permissions) cover differences between providers.

[^permission-policy]: [permissions/mod.rs](../../crates/hub/src/permissions/mod.rs) handles write policy and permission decisions.
