---
type: Reference
title: Work Planning
description: The Master creates plans, the Hub dispatches tasks by dependency, and dependent tasks receive results.
tags: [ddd, planning, tasks]
status: stable
generated: { by: codex/gpt-6, at: "2026-12-11T13:54:16Z" }
sources:
  - id: tasks
    resource: https://github.com/startfirstbyte/strix/tree/025b5da6feb4d9d38ff63d759f5ac5d246e0fa08/crates/hub/src/tasks
    title: Plan creation, task updates, dependency dispatch, and turn settlement
---

# Work Planning

The Hub dispatches tasks whose dependencies are satisfied and passes results to dependent tasks.

## Plans and Dependencies

Only the Master of a room creates a `Plan`. A `Task` is a unit of work with a target label, status, and result. A dependency, recorded in `task_deps` and expressed as `after`, delays dispatch until preceding tasks are complete.[^tasks]

## Assignment and Quota

For an automatic assignment, the Hub considers active members who hold the task label. If nobody holds it, the Hub considers all active members. It prefers members outside known quota windows, then members with fewer open tasks. For tied review candidates, it prefers a member who did not author a direct dependency. The final tie-break favors a non-Master, then the lowest member ID.

When dependencies are complete, a `todo` task may move from a busy or quota-limited assignee to a free member with the task label. An explicit provider pin yields on quota, and the Hub records the move in a room event. The migration treats older assignments as pinned because the earlier schema did not record how the assignee was chosen.

If a usage limit ends an execution turn, the Hub returns the task to `todo`, clears the old assignee's task wake and pending approval requests, and looks for an available replacement. A new assignee receives a fresh assignment naming the former assignee and asking them to inspect the working tree. The task ID and its dependencies stay the same. If appropriate replacements are busy, the Hub rechecks when work settles.

When a provider reports a recognized future reset, the Hub stores it in `members.quota_until` as Unix seconds. Assignment, dispatch, and turn admission respect that window. The scheduler revisits pending tasks when a window expires and issues a new task wake even if the original assignment was read. When every candidate has tried the task and the current provider supplied no reset, the Hub allows one retry with the scheduler's backoff, then waits for manual recovery or another eligible member. When no other member can take the task over, the Hub posts one room event that says what the task waits for. `task_quota_failures` keeps providers that already hit quota on the task out of the replacement pool until a known reset or manual recovery. A usage limit without a reset time also marks the member for one hour in `members.exhausted_until`, which keeps it from being Master. **Resume** and **Restart** clear the member's quota window and mark, and recheck pending tasks immediately. [Dispatch](../../crates/hub/src/tasks/dispatch.rs) · [Quota](../../crates/hub/src/tasks/quota.rs).

## Turn Completion and Task Results

The Hub captures an open task for context. It sets `exec_task_id` only when a wake message references that task or when the task awaits the user and a user message wakes its assignee. In the latter case any user message to that provider counts as an answer. Only execution turns automatically change task status. Write-enabled task turns take the writer lock. A user chat turn with no executing task can also take the lock and write. The room permission mode still applies. A permission decision carries the task ID into the next wake. [Turn capture](../../crates/hub/src/hub/turns.rs) · [Write policy](../../crates/hub/src/permissions/mod.rs).

A turn with a user chat wake preserves the existing wait state and requires an explicit `hub_task_update` to change the outcome, even when a task assignment arrives in the same batch. Task-only turns can still infer completion from the final reply. The reply does not change any task that the agent updated with `hub_task_update` in the turn. If a chat turn leaves its task running with nothing to wait for, the Hub asks the assignee once for the outcome. If that turn states none, the task waits for the user. It states one with `hub_task_update`, or with a reply that starts with `DONE`, `ASK`, or `BLOCKED` when the user did not also send a message.[^tasks]

When a task is marked `done` during a turn, `pending_results` keeps dependent tasks in `waiting_dep` until that turn settles. The Hub's `settle_task_turn` stores the final reply's message ID as `result_msg_id` when available, then dispatches tasks that are ready. If there is no final reply, the next task receives the notes. `reset_interrupted_tasks` handles held tasks after the Hub restarts.[^tasks]

For example, task B depends on task A. If A reports `done` during a turn, B still waits. Once the Hub settles A's turn, it dispatches B with A's result or notes. The regression test is `dependent_task_waits_for_the_turn_that_marked_its_dependency_done`. [Task dispatch](../../crates/hub/src/tasks/dispatch.rs) · [Task tests](../../crates/hub/src/tasks/tests.rs).

## Task Status Changes

`tasks/status.rs` is the only code that writes `tasks.status`. Each change names who caused it (`Actor`: the agent through `hub_task_update`, turn settlement, the user, or the Hub) and what happened (`Event`), and `transition` decides from the current status whether the change is allowed and which columns it touches. `apply` then writes it. Callers keep their own transaction, authorization, notifications and dispatch.

The same event can behave differently by actor, and the rules keep that. An agent can cancel a `done` task, but the user cannot. Completing a `cancelled` task is rejected for the agent and the user with `Task #N was cancelled`. Turn settlement acts only on `queued`, `running` and `failed` tasks. Only settlement stores `result_msg_id` when completing. Rejected changes return the error to the caller and leave the task untouched.

Each applied change logs `Task status changed` at `debug` with the task ID, actor, event name, target status and rows written. The event never includes notes or task text. The regression tests are `transition_matrix` and `task_status_writes_stay_in_this_module`. [State machine and tests](../../crates/hub/src/tasks/status.rs).

## Task Entry Points

- `hub_tasks` accepts a task list or a versioned harness profile. Both use the same task assignment and dependency rules.
- `hub_task_update` submits task status and evidence. `hub_task_review` records the outcome of an assigned independent review round.
- `POST /api/tasks/{id}` receives task actions from the UI.

All three, and the Hub's own dispatch and restart recovery, change status through the state machine above.

See Rooms and Chat for how work reaches a member's inbox and Agent Execution for when the turn ends. [Rooms and Chat](rooms-and-chat.md) · [Agent Execution](agent-execution.md).

## Harness Profiles

A profile defines named steps with a label, instructions, dependencies on other steps, and optional completion gates. Strix validates the steps and gate parameters before writing the plan. It stores the profile and the version of each gate with the plan.

Before a task completes, Strix checks all of the step's gates. A rejection blocks the task and shows the reason. A wait holds the task and its dependents until the gate can pass. Strix rechecks pending completions when settling task changes and every five seconds. The task's **Mark done** action submits an explicit user decision to the gates.

A gate can set `timeout_secs`, which defaults to 3,600 seconds. When a wait reaches its deadline or a required peer is unavailable, `on_stuck` defaults to `ask_user`. A profile can opt into `allow_self_check`, which accepts the submitted completion for that gate. An unavailable snapshotted gate version always waits for the user and requires restoring that version before the gate can pass. These outcomes are stored with the task.

Task lists submitted through `hub_tasks` use the built-in `software` profile. An explicitly supplied profile takes precedence. The software gates require criteria from a task list. Plans created before this change keep their saved rules. Each new software task has a non-empty `done_when` list, and `level` defaults to `standard`.

| Level | Verification |
| --- | --- |
| `light` | Evidence for each criterion. |
| `standard` | Analysis and testing of affected behavior, with evidence for each criterion. |
| `deep` | Root cause and impact analysis, testing, and independent review after evidence is submitted. |

Call `hub_task_update` with `state: "done"` and one `evidence` entry per criterion. Each entry includes the 1-based `criterion` number and concrete `detail`. Strix checks that evidence is present. A normal reply with missing evidence prompts the assignee once, then blocks the task if evidence is still missing.

For deep work, the Hub assigns an eligible member of a different provider, preferring a member with the Code review label. The reviewer submits findings with `hub_task_review` and the assigned round number. An empty findings list approves the task. Findings from the first round return the task to its assignee for changes and fresh evidence. Findings from the second round go to the user, who can mark the task done, cancel it, or choose **Request review**. That sends the findings back to the assignee and allows one more verified round, as often as the user wants.

A reviewer that is out of quota is not chosen. A reviewer that ends a turn without a result gets one reminder. After the next turn without a result, the Hub assigns another provider. A turn that ends while the reviewer waits for a permission decision does not count. If none is available, the task waits for the user instead of passing with a self-check, and **Request review** asks again. A review that arrives after the one-hour deadline still counts while the task waits. A reviewer added to the room during that wait is assigned at the next gate check.

When the room has no other provider at all, the task records a visible self-check note. **Mark done** explicitly records skipped verification for a software task. The user can direct the Master to choose a level before plan creation. The saved profile fixes that level for the life of the plan.

## Failed, Waiting, and Stopped Tasks

- A failed task turn is retried automatically until three turns in a row have failed. Then a room event names the options, and the plan is reported to the Master as blocked. **Retry**, Resume, or Restart begins a new count.
- **Retry** on a task whose assignee has another open task returns the task to `todo` with the same assignee. It starts after the other task ends. A task that used up its attempts is not waited for: it becomes `blocked`, also when it stops after the retry, and the room is told.
- Removing a member moves its open tasks to members still in the room, preferring label holders that are not out of quota. They are cancelled, with their dependents, only when no member is left. A task that waits for an answer keeps waiting on a member with no other open task; if every member has one, it returns to `todo`. A stopped task becomes `blocked`. The next assignment names who ran the task, and earlier evidence and unfinished reviews are cleared. [Handoff](../../crates/hub/src/tasks/handoff.rs).
- A task whose assignee asked another agent waits for the user when that agent's turn ends without an answer, or when the agent leaves the room, and nobody else can still answer.
- A Hub restart recovers only tasks that were running. A task that waits for the user or a provider keeps its state.
- The Master gets a plan report each time a task of the plan is blocked or uses up its attempts. Once no task of the plan is stopped, the next outcome of the plan is reported again. Automatic attempts in between are not reported.

### What a Waiting Task Shows

The task list says what holds a task that is not progressing. It only reads what the Hub stores, so it changes no task state. [Wait reasons](../../crates/hub/src/tasks/wait.rs).

| Cause | What the task row and its detail show |
| --- | --- |
| Unfinished dependency | The labels of the blocking tasks. Choosing one opens that task. |
| Pending permission request | A link to the approval card. It comes before any other reason of a running task. |
| Question for an agent | Who must answer and the question: the note of the wait, else the assignee's last message on the task. |
| Question for the user | A **Show question** link to the panel above the message box, once the assignee's turn ends. Until then, the note of the wait. The panel shows the reply that asked, else the whole note of the wait, else the assignee's last message on the task. |
| Gate or review decision | Who must decide and the note of the wait. The task's own buttons make the decision. |
| Usage limit | The reported reset as the retry time, or that the reset is unknown. A task that waits for an agent with a known reset shows it too. |
| Failed turn with an automatic attempt pending | The time of the next attempt. |

A task that waits for the writer lock, a busy agent or free memory still shows **Queued**.

[^tasks]: [plan.rs](../../crates/hub/src/tasks/plan.rs) validates and inserts plans; [dispatch.rs](../../crates/hub/src/tasks/dispatch.rs) releases dependencies and reports plan outcomes; [settlement.rs](../../crates/hub/src/tasks/settlement.rs) settles turns and recovers interrupted tasks; [actions.rs](../../crates/hub/src/tasks/actions.rs) handles updates, room views, and user actions.
