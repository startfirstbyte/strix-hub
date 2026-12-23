---
type: Design
title: Waiting Reply Proposal
description: Send a queued message to a separate read-only run of the agent, without waiting.
tags: [scheduler, turns, inbox, permissions, rooms]
status: draft
---

# Waiting Reply Proposal

A queued message gets a **Send now** button. It starts an **answer run**: a second, read-only provider process for the same member. It replies, or says that the work has to wait. It runs while the member waits for the writer lock and while the member's own turn is running.

Facts come from `main` at `e4ac83ce`. "Yes" under Verified means read in the source. Steps 1 to 4 of the [Implementation Order](#implementation-order) are implemented. Shipped behavior is in [Answer Runs](../domain/agent-execution.md#answer-runs).

## Request

> khi tôi đang ở trong 1 room và chat thì đó là câu hỏi dành cho các task vụ trong đó không cần chuyển, lúc đó tôi muốn có 1 process khác trả lời hoặc bảo tôi đợi

> Viết spec

> tại sao không thêm một lock để agent xác định việc sửa file hay không ví dụ các file agent sẽ sửa có lock tạm trong memory hay đâu đó chẳng hạn ?
> 1. process thứ 2 trả lời bình thường, không sửa file là được
> 2. có button send để gửi ngay khỏi queue
> 3. ok trả lời bị lặp không sao
> 4. ok

## Goals and Non-Goals

| Goal | Non-goal |
| --- | --- |
| The user gets an answer, or is told to wait, without waiting for a turn. | Two runs of one member that both change files. |
| No request is lost. | Starting an answer run without the user. |
| The answer run changes nothing but the chat. | Changing which turns may write, or how the writer lock works. |
| | Hub tools inside an answer run. |

## Current Rules

| ID | Rule | Source | Verified |
| --- | --- | --- | --- |
| C1 | One write turn runs per room and per Git working tree. | `writer_lock_held` in [scheduler.rs](../../crates/hub/src/agents/scheduler.rs) | Yes |
| C2 | A turn woken by a user message, with no executing task, is a write turn, so a question waits for the lock. | `label_turn_access`, same file | Yes |
| C3 | The Hub runs one turn per member. Turn slots are a local of the agent loop, keyed by member ID. | `RunningTurns`, same file | Yes |
| C4 | A Hub tool call is identified by the member's key and judged by the member's running turn. | `find_member` in [members.rs](../../crates/hub/src/hub/members.rs), `label_writer` in [policy.rs](../../crates/hub/src/permissions/policy.rs) | Yes |
| C5 | A full briefing prints the member's key and the write access of its running turn. | [briefing.rs](../../crates/hub/src/hub/briefing.rs) | Yes |
| C6 | `agent_job` copies the running turn's access and rules into the job it builds. | [jobs.rs](../../crates/hub/src/agents/jobs.rs) | Yes |
| C7 | The turn runner and the Codex adapter write state keyed by member ID: session, prompt waits, approvals, activity, permission rules, and denials. | [turn.rs](../../crates/hub/src/agents/turn.rs), [review_rpc.rs](../../crates/hub/src/agents/providers/review_rpc.rs) | Yes for approvals and prompt waits |
| C8 | Codex refuses to start without the Strix MCP server in its configuration. | [codex.rs](../../crates/hub/src/agents/providers/codex.rs) | Yes |
| C9 | A read request with no reply gets a "finished without a reply" event. Any later reply that points at the request counts. | `report_unanswered_requests` in scheduler.rs | Yes |
| C10 | A turn reply that repeats an earlier message of the member reuses it. | `post_turn_reply` in [turns.rs](../../crates/hub/src/hub/turns.rs) | Yes |
| C11 | A Master with a long usage limit loses the role on the next scheduler tick, running turn or not. | `check_exhausted_masters` in [master.rs](../../crates/hub/src/hub/master.rs) | Yes |
| C12 | The chat timeline leaves out a message while it is queued. | [chatTimeline.ts](../../src/components/workspace/chatTimeline.ts) | Yes |
| C14 | A post outside a Hub turn reads the wake messages and plans since the member's last chat message. | `post_turn_reply`, `post_member_message` in turns.rs | Yes |
| C13 | In an Auto room, a Claude writer's edits inside its folder are accepted without asking the Hub, and hooks are off. Codex writes inside its sandbox root without asking. | `configure_permissions` in [claude.rs](../../crates/hub/src/agents/providers/claude.rs), [codex.rs](../../crates/hub/src/agents/providers/codex.rs) | Yes for the arguments |

## Design

The run gets **no member key and no Hub tools**. It reads project files and returns text. This keeps it apart from C4, C5, and C7 by construction.

### Starting a run

Each queued message has **Send now** when its member waits for the writer lock or is running a turn. It is hidden:

- once a run has replied to the message, which then reads **Replied, runs later**;
- for quota, retry, and stopped waits;
- while the member has a task waiting on the user, because the message is that task's answer;
- for an Antigravity member whose project starts programs of its own, because agy starts them whenever it starts.

The Hub refuses a press when the message is no longer queued, the member already has a run, or three runs are active. Runs have their own list and limit. They are never in `RunningTurns` and take no turn slot.

### The run

- A small runner of its own builds the command and starts it. It does not use `agent_job`, the turn runner, or the Codex adapter.
- It has the restricted read profile in every permission mode, no permission rules, and never Full access.
- It starts a new provider session and saves nothing about it.
- **Claude:** the tools `Read`, `Grep`, and `Glob`, with no MCP server and no permission prompt tool. **Codex:** `codex exec` in a read-only sandbox that never asks, with no Strix server, so it needs its own path (C8). It loads neither the user's config, which can add MCP servers, nor their execpolicy rules. **Antigravity:** the read deny list plus `mcp(strix/*)`, and a smaller context, because it takes the prompt on the command line.
- The Hub writes the context into the prompt: room decisions, recent messages including this member's replies, open tasks with their states, and the queued message. It also says which agents of the project are running a turn: for a teammate in the room, the messages it started for, its task, current tool and pending approval, and for another room only that it runs and whether it waits for the user. Building the context marks nothing as read and takes no key or access from a running turn.
- Stop, Restart, Resume, member removal, room deletion, and Hub shutdown cancel it. A project folder cannot be moved while it runs.

### When it ends

- The final text is the reply.
- "Answered" is a last line that is exactly `STRIX_ANSWERED`. The Hub removes it. The prompt allows it only for a pure question that needs no action of any kind: no file change, task, mention, decision, command, or external action.
- The Hub commits in one transaction, after checking again that the run was not cancelled and that the room and member remain:
  - It posts the reply to the message, marked `from_answer_run`, with no task, no plan link, no PR tracking, and no wake.
  - If the line was there, the message is still queued, and the reply is not empty, it delivers that one message.
- Otherwise the message stays queued and runs as today.
- A failed run posts an event. It records no quota and no retry, so it cannot move the Master role (C11). The member's next turn meets the limit itself.

### In the app

- A queued message with a reply shows in the timeline, with the reply under it.
- While a run is active, its button reads **Answering…**.

## File Locks, Considered

The request asks why agents do not lock only the files they will edit. An answer run needs no lock, because it writes nothing. For letting two writers run together, per-file locks do not hold today:

- The Hub does not see an edit before it happens (C13). Claude could be made to ask for every edit. Codex and Antigravity could not without changing how they run.
- An Antigravity run starts the MCP servers of the user's global configuration, as every turn does. A project's own programs are recognized by file name, so another way of declaring them would pass.
- A shell command, such as a formatter, an install, or a Git command, writes files that no one names in advance.
- Both agents share one Git index and branch, so one commit can take the other's changes.
- Builds and tests read the other agent's half-made files.

A [room worktree](room-worktree-proposal.md) separates all four.

## Changes

| Rule | Becomes | Depends on the old rule |
| --- | --- | --- |
| C3 | One turn per member, plus at most one answer run, kept apart. | Putting a run in the turn lists would free the writer lock or replace the turn's cancel token. |
| C9 | A reply from an answer run does not count. | A "please wait" would hide a later turn that did nothing. |
| C10 | A turn never reuses an answer run's reply. | The turn's own reply would not count, and a false event would follow. |
| C12 | A queued message with a reply stays visible. | The reply would appear without its question. |
| Hourly limit on member messages | Answer run replies do not count. | They could mute the running turn's handoff. |
| C14 | A run's reply is not the member's last message. | A later post could miss the user's call, or leave a plan unlinked. |

## Writers

A migration adds `messages.from_answer_run`. The run writes only:

| State | Writer | Change |
| --- | --- | --- |
| `messages`, `inbox` of other members | Commit of an answer run | New. Posts the reply without waking anyone. |
| `inbox` of the member | Commit of an answer run | New. Delivers the one message. |
| List of active runs | Start, cancel, end | New, in memory. |

Turns, restarts, Master handoff, and member removal keep writing `inbox` as they do. A message that they deliver or move is no longer queued for the run, so the run delivers nothing.

## Cases

| ID | Event | State before | Result | Test |
| --- | --- | --- | --- | --- |
| K1 | Send now on a question | Member waits for the lock | Reply, message leaves the queue. | `a_blocked_question_is_answered` |
| K2 | Send now | Member's write turn is running | Same. The turn's session, approvals, rules, activity, and status are unchanged. | `a_run_leaves_the_running_turn_alone` |
| K3 | Send now on a request for any action | | Reply says it waits. The message stays queued. | `an_action_request_stays_queued` |
| K4 | Press again, or a fourth run | Run active | Refused. | `answer_runs_are_limited` |
| K5 | The running turn reads the message | Run active | The turn handles it. The run delivers nothing. Both may reply. | `a_taken_message_is_not_delivered_again` |
| K6 | Lock becomes free | Run active | The write turn starts without waiting. | `a_run_does_not_delay_the_turn` |
| K7 | Message waits | Quota, retry, stopped, a task waiting on the user, or an Antigravity project with programs of its own | No button. | `send_now_is_offered_only_when_safe` |
| K8 | Run fails, times out, or hits a limit | | An event. The message stays queued. No quota, retry, or Master change. | `a_failed_run_changes_no_member_state` |
| K9 | Stop, Restart, Resume, member removed, room deleted, shutdown | Run active or about to commit | Cancelled. No reply, nothing delivered. | `a_cancelled_run_commits_nothing` |
| K10 | Hub restarts | Run active | The message stays queued. | The list is in memory only |
| K11 | Master handoff | Run active | The reply is posted. The moved message is not delivered. | `a_taken_message_is_not_delivered_again` |
| K12 | New message | Run active | It queues with its own button. | Same as K4 |
| K13 | Full access room | | The run is read-only. | Provider command tests |
| K14 | Reply mentions a member or a PR | | Nobody is woken. Nothing is tracked. | `an_answer_reply_wakes_nobody` |
| K15 | The later turn ends without a reply, or repeats the run's text | A run replied earlier | Events and replies behave as if the run had not replied. | `the_run_reply_is_not_the_turns_reply` |
| K16 | Project folder change | Run active | Refused. | `a_run_blocks_a_project_move` |
| K18 | A run replied and the message stays queued | | No button. The entry reads "Replied, runs later", and the Hub refuses another run. | `a_replied_message_is_not_offered_again` |
| K19 | User asks what the agents are doing | A turn waits for approval | The context names it. Another room's messages and command are not in it. | `the_context_says_who_is_running_and_what_waits` |
| K17 | Send now on a member that never had a turn | | The context holds no member key. | `an_answer_context_has_no_key` |

Label changes, permission answers and expiry, Cancel, Mark done, Retry, permission mode changes, and low memory keep their current results for turns. None of them changes a run, except that low memory refuses a new one.

## Invariants

| ID | Invariant | Test |
| --- | --- | --- |
| I1 | An answer run changes no file, also while a write turn of the member runs. | Provider command tests, plus a live test per provider |
| I2 | Only the user's button starts a run, one per member and three in all. | K4, K7 |
| I3 | A run delivers only its own message, only if still queued, with a reply and the marker line. | K1, K3, K5, K11 |
| I4 | A run writes nothing keyed by member ID and wakes nobody. | K2, K8, K14 |
| I5 | A run holds no member key and has no Hub tool. | K17 and the provider command tests |
| I6 | A message not delivered by a run runs later as today, including its unanswered notice. | K3, K15 |
| I7 | The writer lock and turn slots are unchanged. | K6, existing tests |

## Risks

- The answer reads files that another turn is editing, so it can describe a half-made change.
- A new session does not know what the running turn has in mind. It only sees messages, tasks, and files.
- The run cannot search older history.
- A model can put the marker line on a request that needs action. The request then leaves the queue with only a reply.
- The run's cost does not appear in room usage in the first version.
- A Codex run ignores the user's config, so a model provider set only there does not apply to it.
- Read-only enforcement was checked on Windows only. Codex on Linux and macOS, and two processes of one provider account at once, are **Unverified**.
- A read-only Codex sandbox can still read files outside the project, as its read turns can.

## Implementation Order

1. The runner, the context builder, the run list, and the commit, with no way to start a run.
2. A live test per provider that a run cannot write. It plants what a running turn or the project could leave behind, such as saved allow rules, a hook and MCP servers, instead of running a turn beside it. Claude and Codex passed on 2026-12-23. Codex first could not read either, until the run took the user's Windows sandbox setting. Antigravity (agy 1.6.3, tested 2026-12-24) did not pass. With `write_file(*)` and command allow rules in the global settings, its deny list still refused every write. But it started an MCP server from the project's `.agents/mcp_config.json` with no tool used, and that server wrote a file. So **Send now** is offered for Antigravity only in a project without programs of its own.
3. The route, the button, and the timeline.
4. Move shipped rules to [Agent Execution](../domain/agent-execution.md) and record the decision in [Design Decisions](decisions.md).

This does not depend on the [Room Worktree Proposal](room-worktree-proposal.md).

## Open Questions

The requester answered Q1 to Q5 on 2026-12-23. Q5 came from the review, Q6 from trying the button on 2026-12-24, and Q7 from the Antigravity test that day.

| Question | Recommendation | Decides | Answer |
| --- | --- | --- | --- |
| Q1. Should a second process answer while the agent itself is running? | No. | Requester | Yes. It answers normally and edits no file. |
| Q2. Does the run start by itself, or from a button? | By itself. | Requester | A **Send** button that sends the queued message at once. |
| Q3. What keeps a message queued? | Everything except an explicit `answered`. | Requester | Accepted. A repeated answer is fine. |
| Q4. Does it apply when a task of the room is waiting too? | Yes. | Requester | Accepted |
| Q5. Is **Send now** hidden for Antigravity until a live test passes? | Yes. A running turn writes allow rules into the global settings, and it is unknown whether the run's deny list beats them. | Requester | Accepted. Hide it until the test passes. |
| Q6. After a reply that keeps the message queued, is the button still offered, and does a run know what the agents are doing? | Hide the button, and tell the run. Three presses gave three replies, and "what are you doing?" got a guess. | Requester | Accepted |
| Q7. Antigravity refused every write but started a project's MCP server. Is **Send now** offered for it? | Yes, except in a project that starts programs of its own. | Requester | Accepted on 2026-12-24 |

## Review

A fresh agent attacked the previous draft on 2026-12-23. That draft gave the run its own key and a list of allowed Hub tools. The review found that the run could read the member's real key from its briefing (C5), inherit the running turn's write access (C6), and overwrite the turn's state (C7). This draft takes its simpler design. It has not been reviewed again.
