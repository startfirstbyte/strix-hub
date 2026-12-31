---
type: Reference
title: Agent Execution
description: Turn scheduling, CLI session resume, and delivery of turn results to other domains.
tags: [ddd, agents, sessions]
status: stable
generated: { by: codex/gpt-6, at: "2026-12-11T13:54:16Z" }
sources:
  - id: runner
    resource: https://github.com/startfirstbyte/strix/tree/4bd679fc7d73d1505c1a018e30b255dc9eee8e9c/crates/hub/src/agents
    title: Agent loop and turn scheduling
---

# Agent Execution

The Hub schedules agent turns, resumes saved CLI sessions, and delivers turn results to chat and work planning. A turn is one provider process invocation triggered by the inbox. It ends with a reply, an error, or a stop.

## Turn Scheduling, Timeouts, and Retries

- The Hub runs one turn per member, with at most three write turns and three read turns at once across rooms. Read turns have their own slots, so long write turns cannot hold up a review. When slots are full, the member whose message has waited longest goes first. One turn at a time holds the writer lock in a room and in a Git working tree, so rooms on the same project folder write one after another. A nested repository or worktree is another tree. A folder outside Git counts as its own tree. The Hub uses the executing task to decide access when a task exists. A user chat turn with no executing task starts as a read turn and takes no writer lock. Read turns of every provider run alongside it, because their profiles cannot modify the working tree. Low memory delays new turns. [Write Access](permissions.md#write-access).
- **Write requests.** A read-only turn that a user chat message woke calls `hub_request_write` when the request needs a file change or a command. After the turn succeeds, its user requests are pending again, and the next turn for them writes and waits for the lock. A Master cannot both create a plan and request write access in one turn. A read-only chat turn that fails, or whose provider cannot prepare the read profile, also runs again as a writer. The requests are kept in memory, so after a Hub restart the agent asks again. An Antigravity member whose project starts programs of its own writes at once.
- The default limit is 60 minutes of active time, configurable through `STRIX_TURN_TIMEOUT_MINS`. Waiting for in-turn approval pauses the clock.
- User and Hub messages, Resume, Restart, and a finished turn wake the scheduler at once through `Hub::scheduler_wake`. A two-second tick covers quota resets, retry waits, and message batches. A turn that has to wait stays in the inbox and does not start a task.[^runner]
- A failed turn records an event and is retried after 1 minute, then 2 minutes. After three failures in a row, the agent stops, one event names the options, and pending requests stay saved. User requests that the failed turn had already read with `hub_read` become pending again, so the retry receives them. A Restart or Resume during a turn does the same. A user message, a permission decision, Resume, Restart, or **Retry** on its task starts again at once. So does new work from the Hub or another agent, such as an assigned task or a mention, with a new count of attempts. The Hub's own message about another attempt at a task that already failed is not new work.[^runner]

## Answer Runs

- **Send now** on a queued message starts a second, read-only provider process for that member. It is offered while the member waits for the writer lock or runs a turn. It is not offered for quota, retry or stopped waits, for a message that a waiting task needs as its answer, or once a run has replied to the message. It is also not offered for Antigravity when the project starts programs of its own: a `mcp_config.json`, `hooks.json`, `plugins.json` or `plugins` entry in an `.agents`, `.agent`, `_agents` or `_agent` folder, at any level up to the repository root. A replied message that still waits reads "Replied, runs later".
- A run is told which agents of the project are running a turn. For a teammate in its room, that includes the messages the turn started for, its task, its current tool and the approval it waits for. For another room, it includes only that the agent runs and whether it waits for the user.
- A run is not a turn. It takes no turn slot or writer lock, has no member key or Hub tool, starts a new provider session, and changes no member status, retry count or usage limit. A member has one run at a time, and three can be active.
- The reply answers the message and wakes nobody. The message leaves the queue only when the reply's last line is the answered marker, which the prompt allows for a pure question. Otherwise the message runs as today, and the reply does not count as that turn's reply.
- A failed run posts one event and leaves the message queued. Stop, Restart, Resume, member removal, room deletion and Hub shutdown cancel a run, and a project folder cannot move while one is active.
- Claude gets only `Read`, `Grep` and `Glob`, with no MCP server. Codex runs `exec` in a read-only sandbox without the user's configuration and execpolicy rules, taking only their Windows sandbox setting. Antigravity gets the read-only deny list, which beats saved allow rules, and a smaller context because it takes its prompt on the command line. agy still starts the MCP servers of the user's global configuration. A live test covers all three.[^answer-live]

## Resume, Restart, and Remove

A CLI session is a conversation or thread that a member can resume across turns. The provider is the CLI that runs the work, such as Claude Code, Antigravity, or Codex.

- **Resume** reuses the CLI session and clears the failure cooldown. If Resume fails, verify the saved session ID first.
- **Restart** starts a new session. Resume and Restart fail for a member that has left the room.
- **Remove** stops the current turn.

On startup, the Hub returns interrupted turns to the waiting state.[^runner]

## Turn Results and Source Paths

Start at [`agent_loop`](../../crates/hub/src/agents/scheduler.rs). The scheduler reads [job settings](../../crates/hub/src/agents/jobs.rs) when it admits a turn. [`run_agent_turn`](../../crates/hub/src/agents/turn.rs) calls [provider dispatch](../../crates/hub/src/agents/providers/mod.rs) to select the execution path. On success, the Hub settles the inbox, sends the reply to Rooms and Chat, and delivers the turn outcome to Work Planning. Permissions and Approval supplies write policy and in-turn decisions. [Rooms and Chat](rooms-and-chat.md) · [Work Planning](work-planning.md) · [Permissions and Approval](permissions.md).

For provider commands, sign-in, and output formats, see the [CLI adapters](../architecture/technical-spec.md#6-agents-launched-by-strix-agents).

## Tests

- `failed_turn_sleeps_with_wake_error_instead_of_going_offline` covers a failed turn. [Agent tests](../../crates/hub/src/agents/tests.rs).
- `scheduler/tests.rs` covers immediate wake-ups, a waiting writer, and read turns beside write turns. [Scheduler tests](../../crates/hub/src/agents/scheduler/tests.rs).
- `commands_resume_exact_thread_and_keep_token_out_of_arguments` covers Codex session resume. [Codex adapter tests](../../crates/hub/src/agents/providers/codex/tests.rs).

[^runner]: [scheduler.rs](../../crates/hub/src/agents/scheduler.rs) schedules turns and settles results. [session.rs](../../crates/hub/src/agents/session.rs) handles session restart and rollover.
[^answer-live]: [Live answer run test](../../crates/hub/src/agents/answer/live.rs). It uses signed-in CLI accounts, so it does not run in CI.
