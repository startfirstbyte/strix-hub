---
type: Design
title: Automatic Handoff Proposal
description: Automatic handoff of the Master role on a usage limit, and of open tasks when a member is removed.
tags: [design, tasks, master, quota, handoff]
status: draft
---

# Automatic Handoff Proposal

The Hub hands over work that would be left behind: the Master role when the Master reaches its usage limit, and open tasks when a member is removed. It follows [Writing Specs](../playbooks/workflows/writing-specs.md). Both parts are implemented: Part A (Master) and Part B (removed members). "Current Rules" describes the code before either.

Facts come from `docs/targeted-test-runs` at `5a67ccd9`. The 117 tests under `tasks::` passed on that commit. A rule without a test name was read from the code and is **Unverified**.

## Request

> Spec chuyển giao task

> Trong trường hợp master hết quota tôi muốn Hub tự chuyển

Later answers: hand over the whole Master role; keep the new Master after the old one's quota resets; prefer a member with the `Planning` label; move a removed member's tasks to another member; stop a running turn before moving its task; any member can receive work; no manual Reassign action; forward the requests the failed Master turn had read, with a note; move the role only for long usage limits; refuse an exhausted member as the user's pick.

## Goals and Non-Goals

| Goal | Non-goal |
| --- | --- |
| A room keeps a Master that can work when the current one reaches its usage limit. | A manual Reassign action. |
| Removing a member keeps its open tasks. | Changing how removal picks the next Master. |
| The receiver knows what was in progress. | A worktree for each task or member. |

## Current Rules

| ID | Rule | Source | Checked by |
| --- | --- | --- | --- |
| M1 | The Master changes when the user picks one, when the Master is removed (lowest member ID), or when a room has none. A usage limit does not change it. | [`set_master`](../../crates/hub/src/hub/labels.rs), [`remove_inner`](../../crates/hub/src/hub/members.rs) | Unverified |
| M2 | A user message without a mention goes to the Master, and also to the only assignee that waits for the user. With no Master, it goes to everyone. | [`post_routed`](../../crates/hub/src/hub/messages.rs) | Unverified |
| M3 | Plan reports go to whoever is Master when they are written. | [`check_plan_completion`](../../crates/hub/src/tasks/dispatch.rs) | Unverified |
| M4 | Only the Master creates plans, cancels tasks through a tool, and updates room decisions. The check runs when the tool is called. | [plan](../../crates/hub/src/tasks/plan.rs), [actions](../../crates/hub/src/tasks/actions.rs), [digest](../../crates/hub/src/hub/digest.rs) | `a_master_cannot_block_another_members_task` |
| M5 | A usage limit stores `quota_until` only when the error reports a reset time. The member is not admitted before it. | [quota](../../crates/hub/src/tasks/quota.rs), [`admit_agent_turn`](../../crates/hub/src/agents/scheduler.rs) | `provider_quota_failures_persist_only_a_reported_future_reset` |
| M6 | Without a reset time, a failed turn is retried after 1 and 2 minutes, then stops until new work or a user action. | [`note_turn_done`](../../crates/hub/src/agents/scheduler.rs) | Unverified |
| M7 | Removing the Master forwards only unread user chat that has no task and woke nobody else. | [`pending_user_requests`](../../crates/hub/src/hub/members.rs) | Unverified |
| M8 | Only user chat is marked as read by a turn. A failed turn makes it pending again, and clears the marks before the task is settled. | [`settle_inbox_through`](../../crates/hub/src/tasks/dispatch.rs), [`finish_agent_turn`](../../crates/hub/src/agents/scheduler.rs) | Unverified |
| M9 | A successful turn marks every inbox row up to its starting mark as delivered, except a wake raised after it started (changed by [PR 87](https://github.com/startfirstbyte/strix-hub/pull/87)). | [`settle_inbox_through`](../../crates/hub/src/tasks/dispatch.rs) | Tests in [`scheduler/tests.rs`](../../crates/hub/src/agents/scheduler/tests.rs) |
| M10 | Quota errors include short rate limits such as `rate limit exceeded`. | [`from_failure`](../../crates/hub/src/tasks/stage_history.rs) | Unverified |
| T1 | Only `move_task` updates `tasks.member_id`, and only for a `todo` task. | [`move_task`](../../crates/hub/src/tasks/dispatch.rs) | Unverified |
| T2 | A usage limit returns the task to `todo`, expires its permission requests, and moves it. A member that already failed on it is excluded. Label holders are preferred; others are considered only when no candidate holds the label. | [`select_assignee`](../../crates/hub/src/tasks/dispatch.rs) | `running_pinned_task_hands_off_on_quota_even_after_reading_the_assignment` |
| T3 | Removing a member cancels its open tasks and every task that depends on them. | [`on_member_removed`](../../crates/hub/src/tasks/dispatch.rs) | `cascade_cancel_and_member_remove_and_label_loss` |
| T4 | Only the current assignee's turn changes a task's status. | [`load_turn_task`](../../crates/hub/src/tasks/settlement.rs) | Unverified |
| T5 | An agent's answer resumes a task only if the asker is still its assignee. | [`summarize_wakes`](../../crates/hub/src/hub/turns.rs) | Unverified |
| T6 | Resume and Restart start the member's `failed` tasks again. | [`restart_failed`](../../crates/hub/src/tasks/retry.rs) | Unverified |

## Hidden Assumptions

Each would break if only the obvious line changed.

| ID | Assumption | What breaks |
| --- | --- | --- |
| H1 | Forwarding on removal selects unread user chat only (M7). | Reused for a usage limit, it leaves plan reports and agent questions behind. |
| H2 | A failed turn's read requests become pending again for the same member (M8). | The old Master runs them again after the role has moved. |
| H3 | Dispatch skips a `todo` task whose assignee left the room. | A moved task must get an assignee who is in the room, even if all are out of quota. |
| H4 | The "continue the unfinished work" note needs a quota failure record of the current assignee. | A task dispatched later has no record of who worked on it. |
| H5 | Without a reset time, nothing marks a member as out of quota for the room (M5). | The role could move back and forth between exhausted members. |
| H6 | A running turn settles rows that arrived before its starting mark. PR 87 removed this for wakes (M9). | Nothing: a forwarded request now stays pending. |
| H7 | A member that is out of quota runs no turn (M5). | A Master that was already out of quota never triggers a handoff from a failed turn. |
| H8 | A member holds at most one `queued`, `running`, or `failed` task, and a turn runs only that one. | Moving a waiting or failed task to a member that already holds one loses the second. Found while implementing Part B. |

## Affected Writers and Readers

The user interface was not reviewed.

- **Writers of the Master:** `set_master`, room creation, launch into a room with no Master, removal, and a migration.
- **Readers of the Master:** the M4 checks, the turn prompt and briefing, plan linking and final-reply wakes, the canvas comment fallback, the assignment ranking, message routing, plan reports, and new-room defaults, which copy the latest room's Master.
- **Readers of `tasks.member_id`:** the member's open task, turn settlement, `restart_failed`, reviewer selection, unanswered-question handling, the asker check (T5), and the `pending_assignments` view.

## Proposal

### Eligible member

A member is exhausted while its `quota_until` is more than 15 minutes away, or while it carries a no-reset mark. Any member gets the mark when a turn fails on a usage limit without a reset time. A successful turn, Resume, Restart, or one hour clears it. A usage limit is any recognized quota error other than a rate limit. A shorter limit, or a rate limit without a reset time, does not exhaust a member: it waits and retries. An eligible member is Strix-launched, in the room, not exhausted, not waiting for any quota reset, and not stopped after three failed turns.

Picking an exhausted member as Master is refused. The error shows the reset time, or asks for Resume when none is known.

### Part A: Master handoff

The rule is a condition, not one event: **when the Master is exhausted and another member is eligible, the role moves.** The Hub checks it when a turn fails on a usage limit, when the Master changes, when a member joins, leaves, resumes, or restarts, and when a quota reset or mark expires.

One database transaction does this:

1. Choose an eligible member. Prefer the `Planning` label, then the lowest member ID.
2. Make it Master, only if the exhausted member is still Master.
3. Forward the pending work: user requests, plan reports, and agent questions, both unread and read by the failed turn.
4. Remove the old Master's wake for that work and expire its pending permission requests that belong to no task. An answer about the old Master's own task is not forwarded; the task keeps its requests and moves by T2.
5. Post a room event and send everyone a full briefing. When work moved, wake the new Master as after a user action.

After a failed turn, the transaction is the one that returns read messages to pending, before the read marks are cleared. A turn that was already running on the new Master does not settle the forwarded rows.

A request carries its history with it, across retries and later handoffs. If a failed attempt created a plan, the request is not forwarded and the new Master is told about the plan. Otherwise it carries the note that part of the work may be done.

### Part B: Tasks of a removed member

Instead of cancelling, the Hub assigns each open task to a member in the room, in this order: label holders that are not out of quota, any member that is not out of quota, any label holder, anyone. A member stopped after failed turns counts, because new work restarts it. Ties go to the fewest open tasks, a non-Master, then the lowest ID. Earlier quota failures lower a member's rank but never exclude it. The task is not pinned.

| State | After the move |
| --- | --- |
| `queued`, retrying `failed`, or `running` without a wait | `todo`, then dispatched. |
| `running`, waiting for the user or an agent | Same state and wait, on a member that holds no other open task. It is not woken until the answer arrives. If every member holds one, the task returns to `todo` and the assignment carries the question. |
| `running`, waiting for a gate or review | `todo`. Completion, evidence, and unfinished review are cleared. |
| `blocked` | Same status, until Retry. |
| stopped `failed` | `blocked`, until Retry, so it does not occupy the new assignee (H8). |

The task stores who worked on it before. Whenever it is dispatched, the assignment names that member and asks the receiver to review `git status` and `git diff`.

## Changes

| Rule | Becomes | What depends on the old rule |
| --- | --- | --- |
| M1 | A long usage limit also changes the Master, and an exhausted member cannot be picked. | M2, M3, M4, the turn prompt, new-room defaults. |
| M8 | Plan reports and agent messages read by a turn are recorded too. | Redelivery on failure, Restart, and Resume. |
| T1 | Removal also updates `tasks.member_id`, through one handoff function. | Status transitions, wakes, permissions, gates. |
| T3 | Tasks are cancelled only when no member remains. | Dependents, plan reports. |
| T5 | A waiting task's answers follow the new assignee. | Unanswered-question handling. |

A [schema migration](../playbooks/agent-guidance.md#change-the-repository-and-update-documentation) adds the no-reset mark, the history of a request a failed turn had taken, and a task's former assignee. Existing rows start empty. [`status.rs`](../../crates/hub/src/tasks/status.rs) needs a Hub handoff event, which also clears a pending completion.

## Cases

Master handoff tests are in [`scheduler/tests/master.rs`](../../crates/hub/src/agents/scheduler/tests/master.rs), except A12. A12 and the removed-member tests are in [`tasks/tests.rs`](../../crates/hub/src/tasks/tests.rs). A row with no test is not covered by one yet.

### Master handoff

| ID | Situation | Result | Test |
| --- | --- | --- | --- |
| A1 | Usage limit with a reset time | Role moves. | `master_moves_on_quota` |
| A2 | Usage limit without a reset time | Role moves. The old Master gets the mark. | `master_moves_on_quota_without_reset` |
| A3 | No eligible member | Role stays. One room event for each exhausted period. Checked again on the events in Part A. | `candidate_appears_later` |
| A4 | Other failure or timeout | No change. | `master_stays_on_other_failure` |
| A5 | Turn stopped, or the user resumed or restarted during it | No change. | `stopped_turn_does_not_move_master` |
| A6 | The user picked another Master while the turn ran | The new pick stays, because it is not exhausted. | `user_choice_stays` |
| A7 | Unread user requests, plan reports, agent questions | Forwarded. The old Master loses the wake. | `new_master_gets_pending_work` |
| A8 | Messages the failed turn had read, no plan created | Forwarded with a note. | `master_moves_on_quota` |
| A9 | Read requests, plan created in any attempt | Not forwarded. The new Master is told about the plan. | `created_plan_is_not_repeated`, `a_plan_of_an_earlier_attempt_is_not_repeated` |
| A10 | The new Master is in a turn | It gains the Master tools at once and its prompt changes on the next turn. That turn does not settle the forwarded rows. | `busy_new_master_keeps_requests` |
| A11 | The new Master fails before reading | The next Master gets the requests with the same note. | `note_survives_second_handoff` |
| A12 | The Master was executing a task | The role moves first, then the task (T2). | `master_task_and_role_both_move` |
| A13 | The user picks a member that is exhausted | Refused, with the reset time or a request to Resume. | `picking_exhausted_master_is_refused` |
| A14 | Removal picks an exhausted Master | M1 applies, then the role moves again. | `removal_then_quota_handoff` |
| A15 | A member resumes, joins, or leaves while A3 holds | The condition is checked again. | `candidate_appears_later` |
| A16 | The old Master's quota resets | It stays a member. The new Master keeps the role. | `reset_does_not_return_master` |
| A17 | A limit that resets within 15 minutes, or a rate limit without a reset time | The role stays. The Master waits and retries. | `short_limit_keeps_master` |
| A18 | Permission answered after the handoff | The request has expired. The old Master is not woken. | `old_master_permission_is_expired` |
| A19 | Hub stops during a Master turn or a handoff | The handoff is complete or absent. Startup checks the condition. | — |
| A20 | Room is closed or deleted | No handoff. | `closed_room_keeps_master` |

### Tasks of a removed member

| ID | Situation | Result | Test |
| --- | --- | --- | --- |
| B1 | `todo`, including waiting for a dependency | New assignee. Dispatched when ready. | — |
| B2 | `queued` or `running` without a wait | `todo`, then dispatched. A running turn is stopped, and a new write turn waits for it to exit. | `removal_moves_a_task_and_names_who_ran_it` |
| B3 | Waiting for the user or an agent | Keeps waiting on a member with no open task, else returns to `todo` with the question. Old permission requests expire. | `removal_keeps_a_wait_until_the_user_answers`, `removal_requeues_a_wait_when_nobody_is_free` |
| B4 | An agent answers after the move | The answer resumes the new assignee. | `a_late_answer_reaches_the_new_assignee` |
| B5 | Waiting for a gate or review | Verification cleared. New evidence is required. | `removal_asks_the_new_assignee_to_verify_again` |
| B6 | `blocked` or stopped `failed` | `blocked`. Retry runs it. | `removal_keeps_a_stopped_task_stopped_until_retry` |
| B7 | `done` or `cancelled` | Unchanged. | — |
| B8 | All members busy or out of quota | Assigned anyway and waits. | — |
| B9 | The only candidate failed on this task before | Still assigned (ranking above). | — |
| B10 | No member left | Cancelled with its dependents, as now. | `removing_the_last_member_cancels_its_tasks` |
| B11 | The receiver is the pending reviewer | Another reviewer is chosen, or the user is told. | `removal_asks_the_new_assignee_to_verify_again` |
| B12 | The removed member was also Master | The Master changes first (M1), then tasks move. | — |
| B13 | The removed member's turn ends late | Nothing changes (T4). | — |
| B14 | The task is dispatched later than the move | The assignment still names the former assignee. | `removal_keeps_a_stopped_task_stopped_until_retry` |

No free turn slot, low memory, and another room writing in the same working tree only delay the new turn. Retry, Cancel, and Mark done act on the new assignee. A label change does not trigger either handoff.

## Invariants

| ID | Invariant | Test |
| --- | --- | --- |
| I1 | A room with a Strix-launched member has exactly one Master. | `removal_then_quota_handoff` |
| I2 | The Hub moves the role only away from an exhausted Master. | `user_choice_stays` |
| I3 | A Hub handoff only picks an eligible member. | `candidate_appears_later` |
| I4 | After a handoff, exactly one member has a wake for each forwarded message. | `new_master_gets_pending_work` |
| I5 | A forwarded message is delivered only by a turn that could read it. | `busy_new_master_keeps_requests` |
| I6 | A request that produced a plan is never forwarded as new work. | `created_plan_is_not_repeated` |
| I7 | An open task's assignee is in the room. | `removal_moves_a_task_and_names_who_ran_it` |
| I8 | Removing a member cancels a task only when no member remains. | `removing_the_last_member_cancels_its_tasks` |
| I9 | After a task moves, nothing from the former assignee changes it. | — |
| I10 | If a turn ran for a moved task, each later assignment names who ran it. | `removal_keeps_a_stopped_task_stopped_until_retry` |

## Open Questions

None. The answers are recorded under [Request](#request). The 15-minute threshold is a starting value.

## Found but Out of Scope

These exist today. They were read from the code, not reproduced.

- A retried task that waits and then moves because of quota does not tell the new assignee to continue earlier work.
- The reviewer is compared with the current assignee only, so a former assignee can review work it partly wrote.
- A reset given with a date, for example a weekly limit, may not be read. The member then counts as exhausted for one hour at a time.
- Antigravity can retry a quota error inside its own process until the turn times out. A timeout does not move the role.

## Review

A separate read-only agent tried to break an earlier draft and reported 12 findings, which this version addresses. It ran no tests. Not reviewed: real provider error strings (Antigravity's may match no pattern in M10), the user interface, in-turn approvals, Full access revocation, custom harness gates, and migration mechanics.

## Ready to Implement

- [x] Each current rule links to source or is marked **Unverified**.
- [x] Every writer of the affected state is listed.
- [x] Every event is covered or set aside with a reason.
- [x] No open question affects a case or an invariant.
- [x] Every invariant and changed case names a test.
- [x] Schema changes and existing data have a migration plan.
- [x] A reviewer who did not write the spec has tried to break it.
