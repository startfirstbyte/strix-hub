---
type: Reference
title: Work Planning
description: The Master creates plans, the Hub dispatches tasks by dependency, and dependent tasks receive results.
tags: [ddd, planning, tasks]
status: stable
generated: { by: codex/gpt-6, at: "2026-12-11T13:54:16Z" }
sources:
  - id: tasks
    resource: https://github.com/startfirstbyte/strix/blob/7d19a70e30e86b4b1dfd0cf73e10d451fbf92dc0/crates/hub/src/tasks/mod.rs
    title: Plan creation, task updates, and dependency dispatch
---

# Work Planning

| Term | Meaning |
|---|---|
| Plan (`Plan`) | A group of tasks created by the Master in a `labels` room. |
| Task (`Task`) | A unit of work with a target label, status, and result. |
| Dependency (`task_deps`, `after`) | A relationship that delays dispatch until preceding tasks are complete. |
| Task Result (`result_msg_id`) | The final reply's message ID recorded as the result of a task. |

**Rules.** Only the Master of a `labels` room creates a plan. When a task is marked `done` during a turn, `pending_results` keeps dependent tasks in `waiting_dep` until that turn settles. `settle_task_turn` stores the result message ID when available, then dispatches tasks that are ready. If there is no final reply, the next task receives the notes. `reset_interrupted_tasks` handles held tasks after the Hub restarts.[^tasks]

**Code path.** `hub_tasks` calls `Hub::create_tasks`, `hub_task_update` calls `Hub::update_task`, and `POST /api/tasks/{id}` handles actions from the UI. See [tasks/mod.rs](../../crates/hub/src/tasks/mod.rs) for dispatch, [Rooms and Chat](rooms-and-chat.md) for the inbox, and [Agent Execution](agent-execution.md) for the end-of-turn boundary.

**Example.** Task B depends on A. If A reports `done` during a turn, B still waits. Once the Hub settles A's turn, it dispatches B with A's result or notes. See `settle_task_turn` and the test `dependent_task_waits_for_the_turn_that_marked_its_dependency_done`.

[^tasks]: [tasks/mod.rs](../../crates/hub/src/tasks/mod.rs) settles tasks, releases dependencies, and reports plan outcomes.
