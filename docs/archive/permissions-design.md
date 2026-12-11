---
type: Design
title: Permission approval design
description: The original two-phase permission approval design and review history.
tags: [design, permissions, history]
status: deprecated
sources:
  - id: original-design
    resource: https://github.com/startfirstbyte/strix/blob/c85dba04c036121566eb9ffee8567ece67315beb/docs/permissions-design.md
    title: Full permission approval design and reviews
---

# Permission Approval Design

The original design had two phases. The first handled approval after a turn and then woke the agent again. The second let Claude wait for and receive a decision during the same turn.[^original-design]

- [Design and reviews at commit `c85dba0`](https://github.com/startfirstbyte/strix/blob/c85dba04c036121566eb9ffee8567ece67315beb/docs/permissions-design.md)
- [Room, role, and permission decisions](../design/decisions.md#rooms-roles-and-permissions) and [current agent lifecycle](../architecture/technical-spec.md#6-agents-launched-by-strix-agents)

[^original-design]: Read the full design from the checkout with `git show c85dba0:docs/permissions-design.md`.
