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

The Hub dispatches tasks whose dependencies are satisfied and passes results to dependent tasks.

## Plans and Dependencies

Only the Master of a `labels` room creates a `Plan`. A `Task` is a unit of work with a target label, status, and result. A dependency, recorded in `task_deps` and expressed as `after`, delays dispatch until preceding tasks are complete.[^tasks]

## Turn Completion and Task Results

The Hub captures an open task for context. It sets `exec_task_id` only when a wake message references that task or when the task awaits the user and a user message wakes its assignee. In the latter case any user message to that provider counts as an answer. Only execution turns automatically change task status. During an editing turn the assignee can write even without the Code label, subject to the room permission mode. A permission decision carries the task ID into the next wake. [Turn capture](../../crates/hub/src/hub.rs) · [Write policy](../../crates/hub/src/permissions/mod.rs).

A turn with a user chat wake preserves the existing wait state and requires an explicit `hub_task_update` to change the outcome, even when a task assignment arrives in the same batch. Task-only turns can still infer completion from the final reply.[^tasks]

When a task is marked `done` during a turn, `pending_results` keeps dependent tasks in `waiting_dep` until that turn settles. The Hub's `settle_task_turn` stores the final reply's message ID as `result_msg_id` when available, then dispatches tasks that are ready. If there is no final reply, the next task receives the notes. `reset_interrupted_tasks` handles held tasks after the Hub restarts.[^tasks]

For example, task B depends on task A. If A reports `done` during a turn, B still waits. Once the Hub settles A's turn, it dispatches B with A's result or notes. The regression test is `dependent_task_waits_for_the_turn_that_marked_its_dependency_done`. [Task dispatch and tests](../../crates/hub/src/tasks/mod.rs).

## Task Entry Points

- `hub_tasks` calls `Hub::create_tasks`.
- `hub_task_update` calls `Hub::update_task`.
- `POST /api/tasks/{id}` receives task actions from the UI.

See Rooms and Chat for how work reaches a member's inbox and Agent Execution for when the turn ends. [Rooms and Chat](rooms-and-chat.md) · [Agent Execution](agent-execution.md).

[^tasks]: [tasks/mod.rs](../../crates/hub/src/tasks/mod.rs) settles tasks, releases dependencies, and reports plan outcomes.
