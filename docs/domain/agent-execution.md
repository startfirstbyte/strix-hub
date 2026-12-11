---
type: Reference
title: Agent Execution
description: Turn scheduling, CLI session resume, and delivery of turn results to other domains.
tags: [ddd, agents, sessions]
status: stable
generated: { by: codex/gpt-6, at: "2026-12-11T13:54:16Z" }
sources:
  - id: runner
    resource: https://github.com/startfirstbyte/strix/blob/7d19a70e30e86b4b1dfd0cf73e10d451fbf92dc0/crates/hub/src/agents/mod.rs
    title: Agent loop and turn scheduling
---

# Agent Execution

The Hub schedules agent turns, resumes saved CLI sessions, and delivers turn results to chat and work planning. A turn is one provider process invocation triggered by the inbox. It ends with a reply, an error, or a stop.

## Turn Scheduling, Timeouts, and Retries

- The Hub runs one turn per member and at most three in parallel. It runs write-enabled turns in the same `labels` room one at a time. Low memory delays new turns.
- The default limit is 60 minutes of active time, configurable through `STRIX_TURN_TIMEOUT_MINS`. Waiting for in-turn approval pauses the clock.
- A failed turn records an event and retries after 1, 2, or 4 minutes, doubling up to 15 minutes.[^runner]

## Resume, Restart, and Remove

A CLI session is a conversation or thread that a member can resume across turns. The provider is the CLI that runs the work, such as Claude Code, Antigravity, or Codex.

- **Resume** reuses the CLI session and clears the failure cooldown. If Resume fails, verify the saved session ID first.
- **Restart** starts a new session.
- **Remove** stops the current turn.

On startup, the Hub returns interrupted turns to the waiting state.[^runner]

## Turn Results and Source Paths

Follow `agent_loop`, `agent_job`, and `run_agent_turn` in that order. On success, the Hub settles the inbox, sends the reply to Rooms and Chat, and delivers the turn outcome to Work Planning. Permissions and Approval supplies write policy and in-turn decisions. [Agent loop](../../crates/hub/src/agents/mod.rs) · [Rooms and Chat](rooms-and-chat.md) · [Work Planning](work-planning.md) · [Permissions and Approval](permissions.md).

For provider commands, sign-in, and output formats, see the [CLI adapters](../architecture/technical-spec.md#6-agents-launched-by-strix-agents).

## Tests

- `failed_turn_sleeps_with_wake_error_instead_of_going_offline` covers a failed turn. [Agent tests](../../crates/hub/src/agents/mod.rs).
- `commands_resume_exact_thread_and_keep_token_out_of_arguments` covers Codex session resume. [Codex adapter tests](../../crates/hub/src/agents/providers/codex.rs).

[^runner]: [agents/mod.rs](../../crates/hub/src/agents/mod.rs) schedules turns, manages CLI sessions, and settles turn results.
