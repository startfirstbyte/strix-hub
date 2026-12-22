---
type: Design
title: Parallel Provider Execution Proposal
description: Proposed logical architecture for measuring waits and running independent provider work in parallel in labels rooms.
tags: [design, scheduler, permissions, tasks]
status: draft
---

# Parallel Provider Execution Proposal

This draft proposes how a `labels` room can run independent provider work at the same time without weakening write safety. It addresses [issue #232](https://github.com/startfirstbyte/strix/issues/232). It describes logic and data only. It contains no UI design.

Facts below come from `main` at `bc6e745`. Behavior that was not run is marked **Unverified**.

## 1. Goals and Non-Goals

| Goal | Non-goal |
| --- | --- |
| Show why each task waits and how long each stage takes. | A new dashboard. |
| Let read-only turns run beside a write turn. | Two writers in one working tree. |
| Give a task to an idle member that holds the label. | Several members for one provider. |
| Keep work moving after a provider reaches its usage limit. | Moving a started task for reasons other than quota. |

## 2. Current Logic

A task passes four gates before a provider process starts. Each gate has its own definition of "busy".

```mermaid
flowchart LR
    A[Assignment<br/>tasks/plan.rs] --> B[Dispatch<br/>tasks/dispatch.rs]
    B --> C[Turn reservation<br/>agents/scheduler.rs]
    C --> D[Provider command<br/>agents/providers/*]
```

| Gate | Rule today | Source |
| --- | --- | --- |
| Assignment | The first non-Master member with the label. Load is ignored. | `prepare_tasks` |
| Dispatch | A member with a `queued`, `running`, or `failed` task gets no new task. | `dispatch_ready_tasks_for` (`busy_members`) |
| Turn reservation | A turn with `can_write` waits while another member's write turn runs in the same room. At most 3 write turns and 3 read turns run in the Hub, and low memory delays new turns. | `should_defer_code_turn`, `MAX_WRITE_TURNS`, `MAX_READ_TURNS`, `memguard` |
| Provider command | Full access requires a writer. Read-only profiles differ by provider. | `full_access.rs`, `claude.rs`, `antigravity.rs`, `codex.rs` |

### The conflated concept

`can_write` answers two different questions with one value.

| Question | Correct source | Source used today |
| --- | --- | --- |
| May this member ever write? | Member labels | Member labels (`agent_job_from_db`) |
| Will this turn write? | The task the turn executes | Member labels, then widened by the task with `\|=` (`acquire_agent_turn`) |

A member with the `Code` label counts as a writer in every turn, including review, planning, and plain chat. Every member of the observed room holds `Code`, so the writer lock serializes all turns. **Unverified** at runtime; derived from the code.

## 3. Proposed Logic

### 3.1 Capture turn access at admission

The scheduler sets `turn_access` once per turn. Member labels prioritize task assignment.

| Turn | Access |
| --- | --- |
| Executing task with `writes_code = 1` or built-in Testing or Design | `Write` |
| Executing task with any other label | `Read` |
| User chat wake with no executing task | `Write` |
| Other wake with no executing task | `Read` |

Rules:

1. A `Write` turn takes the writer lock. Read turns follow the provider rules in [§3.2](#32-read-profile-must-still-read).
2. A task-based write grant ends when the executing task stops running or starts waiting. A write grant from user chat lasts for the turn.
3. A `Write` turn can use the confirmed room Full access grant if its provider is eligible. A `Read` turn stays in the room's base mode.
4. The scheduler, Hub write policy, and provider command use the captured value.

```mermaid
sequenceDiagram
    participant H as Hub
    participant S as Scheduler
    participant P as Provider process
    H->>S: member has work
    S->>S: classify by executing task or user chat wake
    alt Write or Read with provider lock required
        S->>S: wait while the room writer lock is held
    else Read with no provider lock required
        S->>S: proceed without the writer lock
    end
    S->>P: start with a profile that matches turn_access
```

### 3.2 Read profile must still read

A `Read` turn needs `git diff`, `git show`, and `gh pr diff` to review by commit or PR.

| Provider | Behavior with `can_write = false` in Auto mode | Needed |
| --- | --- | --- |
| Claude | `--tools` drops `Bash` and `PowerShell`. | Allow read-only shell commands. |
| Antigravity | Blocks `command(*)` and `write_file(*)`. | Allow read-only commands. Treat `.strix/` writes as a separate decision. |
| Codex | `read-only` sandbox runs read commands. | None. |

**Unverified:** that each provider can express a read-only shell allowlist. This decides whether rule 1 can ship for all three providers at once. If a provider cannot, its review turns keep the writer lock until it can.

### 3.3 Labels that write without `writes_code`

`Testing` and `Design` have `writes_code = 0` but write files (tests, `target/`, `.strix/canvas/`). Until each turn has its own working tree:

- Keep them under the writer lock, with the same treatment as `Code`.
- Do not widen the `writes_code` meaning. Add a separate label attribute for lock behavior if the two need to differ.

Open question: whether the attribute belongs on the label or on the task.

### 3.4 Wait reason and stage times

Record each wait where it is decided, instead of inferring it later.

| Reason | Decided at |
| --- | --- |
| `dependency` | Dispatch candidate query (an unfinished `task_deps` row). |
| `provider_busy` | Dispatch (`busy_members`) or assignment. |
| `writer_lock` | Turn reservation (`should_defer_code_turn`). |
| `quota` | Turn failure classified as a usage limit. |
| `memory` | Turn reservation (`memguard` hold). |
| `message_batch` | Agent-to-agent wake delay (`AGENT_BATCH_SECS`). |

Store an append-only record per task: `task_id`, `stage`, `reason` (nullable), `at`. Stages are `clarify`, `plan`, `wait`, `run`. Durations are differences between consecutive rows. An append-only record keeps history, avoids update races, and gives the baseline for comparing before and after.

Constraints:

- Write a row only when the stage or reason changes, so the 2-second scheduler tick does not add rows.
- The record is observational. No scheduling decision reads it.

### 3.5 Assignment and rebalancing

When a task has no explicit provider:

| Step | Rule |
| --- | --- |
| 1 | Candidates are members holding the label. |
| 2 | Drop members known to be out of quota. |
| 3 | Prefer members with no open task. Break ties by fewest open tasks. |
| 4 | For a review task, prefer a member who is not the author of the task it depends on. |
| 5 | Keep the current tie-break (non-Master first) last. |

Rebalancing:

- A task moves from `todo`. After an execution turn ends on a usage limit, the Hub returns its task to `todo` for reassignment.
- A `todo` task moves when its member is busy or out of quota and another member with the label is free.
- An explicit provider chosen by the Master is a pin. It moves only when the pinned member is out of quota, and the move is recorded as an event the Master can see.
- After quota ends a turn, the Hub looks for an idle replacement with the label and uses the normal ranking. If no replacement holds the label, the Hub considers other members. If suitable replacements are busy, the task waits for one to become free. The Hub clears the former assignee's task wake and records the handoff in the room. The replacement gets a fresh assignment with instructions to review existing changes.

### 3.6 Quota

- Classify a failed turn as quota when the provider reports a usage limit. Store `quota_until` on the member when the provider gives a reset time.
- Assignment and rebalancing read `quota_until`. Dispatch does not start new work for that member before it.
- If no replacement is available, the task can resume after a known reset. With no reported reset and no replacement left to try, the Hub allows one backed-off retry before waiting for manual recovery or an eligible replacement. A previous quota failure keeps a member out of the replacement pool until a reported reset or manual recovery.
- **Unverified:** the quota error format of each provider. Classification must be tested per provider.

## 4. Invariants

| # | Invariant |
| --- | --- |
| I1 | At most one `Write` turn runs per room working tree. |
| I2 | A `Read` turn cannot modify files in the working tree. |
| I3 | `turn_access` is computed once per turn and shared by scheduler and provider. |
| I4 | A started task changes member only after its execution turn ends on a usage limit. |
| I5 | A task never starts before all its dependencies are `done`. |
| I6 | Wait records never change a scheduling decision. |

## 5. Rollout

| Step | Change | Depends on |
| --- | --- | --- |
| 1 | Wait reason and stage records (3.4). Establishes the baseline. | None |
| 2 | `turn_access` and the writer lock (3.1), including Full access handling and the read profiles (3.2). | Step 1 for measurement |
| 3 | Assignment and rebalancing (3.5), quota (3.6). | Step 1 |
| 4 | `agent-guidance.md`: brief template that quotes the original request, ask-once clarification, review by PR or commit, read-only subagents. | None |

Out of scope here and tracked separately:

- An isolated git worktree per write turn. It is the only way to run two `Write` turns together.
- Several members per provider. Provider and member are one-to-one in a room today, and session, inbox, task queue, and mention names depend on it.
- Mention routing. A message that mentions a provider skips the Master.

## 6. Tests

| Area | Case |
| --- | --- |
| Writer lock | A `Write` turn and a `Read` turn in one room run together. |
| Writer lock | Two `Write` turns in one room run one after another. |
| Writer lock | A user chat turn with no executing task takes the lock even when the member has no labels. |
| Full access | A `Read` turn starts in a room with Full access enabled and reports no writer error. |
| Read profile | For each provider, a review turn reads a diff by commit and a write attempt is rejected. |
| Wait record | Each reason is written once, with the right stage times. |
| Assignment | A task without a provider goes to an idle member holding the label. |
| Assignment | A review goes to a member who is not the author. |
| Rebalance | After an executing turn hits quota, hand off its task to another member or wait and dispatch again after a quota reset. Preserve dependency order. |

## 7. Open Questions

| Question | Impact |
| --- | --- |
| Can each provider express a read-only shell allowlist? | Decides whether step 2 ships for all providers together. |
| Does the lock attribute belong on the label or the task? | Affects how `Testing` and `Design` are treated. |
| How long must wait records be kept? | Affects storage growth. |
