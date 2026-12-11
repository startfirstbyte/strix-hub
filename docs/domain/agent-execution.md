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

| Term | Meaning |
|---|---|
| Provider | The CLI running the work: Claude Code, Antigravity, or Codex. |
| CLI Session | A conversation or thread that the member can resume across turns. |
| Turn | One invocation of the provider process. The inbox triggers it, and it ends with a reply, an error, or a stop. |

**Rules.** The Hub runs one turn per member, at most three in parallel, and serializes write-enabled turns in the same `labels` room. Low memory delays new turns. The default limit is 60 minutes of active time, configurable through `STRIX_TURN_TIMEOUT_MINS`. Waiting for in-turn approval pauses the clock. A failed turn records an event and retries after 1, 2, or 4 minutes, doubling up to 15 minutes.[^runner]

**Resume session.** **Resume** reuses the CLI session and clears the failure cooldown. **Restart** starts a new session. **Remove** stops the current turn. After startup, the Hub returns interrupted turns to the waiting state.[^runner]

**Code path.** Follow `agent_loop` → `agent_job` → `run_agent_turn` in [agents/mod.rs](../../crates/hub/src/agents/mod.rs). On success, the Hub settles the inbox and sends the reply to [Rooms and Chat](rooms-and-chat.md), then delivers the turn outcome to [Work Planning](work-planning.md). [Permissions and Approval](permissions.md) supplies write policy and in-turn decisions. See the [CLI adapter table](../architecture/technical-spec.md#6-agents-launched-by-strix-agents) for a provider command, login flow, or output format. If resuming fails, verify the saved session ID before inspecting the adapter.

**Tests to read.** `failed_turn_sleeps_with_wake_error_instead_of_going_offline` in [agents/mod.rs](../../crates/hub/src/agents/mod.rs) and `commands_resume_exact_thread_and_keep_token_out_of_arguments` in the [Codex adapter](../../crates/hub/src/agents/providers/codex.rs).

[^runner]: [agents/mod.rs](../../crates/hub/src/agents/mod.rs) schedules turns, manages CLI sessions, and settles turn results.
