---
type: Design
title: Apply Permission Mode Now Proposal
description: Stop a running write turn and continue it in the same CLI session with the room's new permission mode.
tags: [permissions, scheduler, turns, sessions]
status: draft
---

# Apply Permission Mode Now Proposal

A new permission mode otherwise reaches an agent at its next turn. **Apply now** changes that: the Hub stops the running write turn and continues it in the same CLI session with the new mode. It works the same way for Claude Code, Codex and Antigravity.

All steps of the [implementation order](#implementation-order) are implemented, so Current Rules describe the code before them. Shipped behavior is in [Permissions](../domain/permissions.md#change-the-mode-during-a-turn) and [Agent Execution](../domain/agent-execution.md#continue-in-a-new-permission-mode).

Facts come from `main` at `7cbd333`. "Yes" under Verified means read in the source. An agent that did not write it reviewed the first draft on 2027-01-01, and this draft includes its findings. The user approved it on 2027-01-01 with the answers in [Open Questions](#open-questions).

## Request

> Làm sao có thể chuyển permission trong turn được không, tôi thấy có những đoạt mà mình nhanh chóng chuyển permission được mà

> Chuyển ngay, cả ba. Viết spec nút áp dụng ngay: ngắt lượt rồi chạy tiếp cùng phiên, chưa sửa code

## Goals and Non-Goals

| Goal | Non-goal |
| --- | --- |
| One click moves a running write turn to the room's current mode. | Changing the mode of a live process. Claude Code accepts that, but no such request was found for Codex or Antigravity. |
| The same behavior for all three providers. | Keeping a command that is running. It is stopped with the turn. |
| The agent keeps its CLI session, its request and its task. | Restarting read turns. Full access does not apply to them. |
| Full access still needs the confirmation and the desktop owner key. | New permission modes, or a mode per member. |

## Current Rules

| ID | Rule | Source | Verified |
| --- | --- | --- | --- |
| C1 | A turn takes the room's mode once, at admission. | `admit_agent_turn` in [scheduler.rs](../../crates/hub/src/agents/scheduler.rs) | Yes |
| C2 | Full access applies only to a write turn. | `begin_full_access_turn` in [full_access.rs](../../crates/hub/src/permissions/full_access.rs) | Yes |
| C3 | Granting Full access changes no running turn. | `grant_full_access` | Yes |
| C4 | Choosing Auto or revoking Full access cancels the running Full access turn. The turn is not run again, and its task waits for the user. | `FullAccessGrant::drop`, `settle_stopped_full_access_turn`, `decide_task_turn` in [settlement.rs](../../crates/hub/src/tasks/settlement.rs) | Yes, and by the test `revoking_full_access_does_not_run_the_turn_again` |
| C5 | At most one write turn runs per room. | `writer_lock_holder` | Yes |
| C6 | Resume stops the turn, marks the member as reopened, and wakes it with an event. | `resume_agent` in [session.rs](../../crates/hub/src/agents/session.rs) | Yes |
| C7 | A stopped turn of a reopened member gets back the user messages it had read. Other messages it had read, such as a permission grant notice, stay delivered. | `finish_turn_since`, `settle_inbox_through` in [dispatch.rs](../../crates/hub/src/tasks/dispatch.rs) | Yes |
| C8 | The task of a stopped turn goes back to `queued` and wakes its assignee. | `TaskTurnDecision::Requeue`, `wake_requeued_task` | Yes |
| C9 | Without an executing task, only a user message or a permission grant notice can make a turn write. An event such as the Resume notice gives a read turn. | `label_turn_access`, `set_admitted_access` in [write_request.rs](../../crates/hub/src/agents/write_request.rs) | Yes |
| C10 | Claude Code's session ID is chosen before the turn. Codex App Server's is saved when its turn starts. | `initial_cli_session`, `start_response` in [codex.rs](../../crates/hub/src/agents/providers/codex.rs) | Yes |
| C11 | Antigravity and `codex exec` report a session ID in their output. The Hub saves it only after the process ends by itself, so a cancelled first turn loses it. | `run_spawned`, `save_session_details` in [turn.rs](../../crates/hub/src/agents/turn.rs) | Yes |
| C12 | The mode, sandbox and tools are passed again on every launch, including a resumed session. | `build_command` of each provider | Yes |
| C13 | Each provider can continue a session whose process was killed in the middle of an action. For Codex this also crosses from App Server (Auto) to `codex exec resume` (Full access), or back. | `uses_codex_review` in [providers/mod.rs](../../crates/hub/src/agents/providers/mod.rs) | The crossing: Yes. The result: [live test](#live-check) on Linux on 2027-01-01 |
| C14 | A cancelled turn reports its end after the Hub sends the kill signal. Nothing waits for the process to exit. | `run_spawned`, `ProcessGroup::drop` in [proctree.rs](../../crates/hub/src/agents/proctree.rs) | Yes |
| C15 | A stopped task turn is queued again even if the agent had set the task to waiting, or a harness gate holds its completion. Revoking Full access keeps that state. | `decide_task_turn` | Yes |
| C16 | The Hub saves a CLI session ID without checking whether Restart replaced the session, both at the end of a process and in Codex App Server. | `save_session_details`, `start_response`, `complete` | Yes |
| C17 | The end of a turn leaves a live approval card expired in a room with a stored mode. In a room without one, a Claude card stays open, and a later **Allow** wakes the agent. | `LiveApproval` and `begin_in_turn_permission` in [live.rs](../../crates/hub/src/permissions/live.rs) | Yes |

Calling today's Resume is not enough. By C9 the continued turn can come back read-only, and then Full access does not apply. By C11 it can lose its session. Resume also wakes the agent after its task was cancelled, and it can run a request again when the turn is already settling.

### Writers of the Affected State

| State | Writers |
| --- | --- |
| `rooms.permission_mode` | `change_room_permission_mode`, and room creation |
| `Hub::full_access_grants` | `grant_full_access`, `revoke_room_full_access`, `revoke_member_full_access`, `end_full_access_without_writers`, `begin_full_access_turn`, `finish_full_access_turn` |
| `Hub::agent_runs` (cancel tokens) | `start_turn`, `stop_agent`, `finish_scheduled_turn`. Cancel only: `cancel_task_turn`, `FullAccessGrant::drop`, `revoke_member_full_access`, Hub shutdown |
| `Hub::resumed_at` | `mark_resumed`, and `purge_room`, which removes the entry |
| `Hub::active_turns` | `register_turn`, `settle_task_turn`, and single fields by `request_write`, skill loading and Claude denials |
| `members.cli_session_id` | `set_agent_session` (called from `save_session_details`, `start_response` and `complete`), `start_fresh_session`, member creation, and the move of old Gemini CLI members to Antigravity in [jobs.rs](../../crates/hub/src/agents/jobs.rs) |

## Changes

| Rule | Becomes | Depends on the old rule |
| --- | --- | --- |
| C1 | Unchanged. The continued turn is a new turn and takes the mode at its own admission. | |
| C3 | Granting still changes no running turn. **Apply now** then restarts it. | The composer hint "Permission mode changes apply to the next turn." |
| C4 | Choosing **Auto** in the menu stops the Full access turn and continues it in Auto. **Revoke Full access** keeps today's behavior. Decided in [Q1](#open-questions). | The revoke notice, `REVOKED_NOTE`, and the [permissions page](../domain/permissions.md#room-permission-mode) |
| C9 | A [continue notice](#settling-the-stopped-turn) also makes a turn without an executing task write. A turn with an executing task follows the task, as today. | `reads_first` and `label_turn_access` know only user messages and grant notices |
| C11, C16 | The Hub saves the session ID as soon as the provider reports it, and never for a cancelled turn. | Nothing reads a missing ID as "the turn never finished" |
| C14 | Every stopped turn waits for its process to exit, for at most 5 seconds. Hub shutdown keeps its own 3-second limit. | Nothing. Resume and Restart gain the same wait. |
| C15 | Apply now keeps a task state that the agent set in the stopped turn. Resume is unchanged. | |

### Which Turn Can Be Applied

A turn is **outdated** when all of these hold:

1. It is a write turn.
2. Its mode differs from the room's current mode. An active Full access grant counts as Full access.
3. It is not cancelled, not settling, and not already being restarted.

By C5 a room has at most one. Room detail returns it as `outdated_mode_member_id`, or null, and the mode it runs in as `outdated_mode`. A null mode with a member is a turn without a stored mode. `full_access_turn` says whether a Full access turn runs.

Two flags on the running turn's entry in `Hub::active_turns` carry the last condition: `settling` and `mode_restart`. They are written and read only while holding the database connection. They disappear with the entry, so no later turn can see them.

### API

| Call | Effect |
| --- | --- |
| `POST /rooms/{code}/permission-mode/apply` | Restarts the outdated turn. Returns `{"restarted": true}`, or `false` when there is none. It changes no mode. When the room's current mode is Full access it needs the owner key, which the desktop app already sends with every call. |
| `POST /rooms/{code}/permission-mode` with `"permission_mode": "auto", "continue_turn": true` | Always saves Auto and ends the grant. If a Full access turn runs and is not settling, it restarts that turn in the same step. The app sends the flag when the user picks **Auto** while Full access is on. Without the flag the call behaves as today. |

The owner key matters because an agent that can read the Strix data directory can call `/api`. Without it, an Auto turn could move itself to Full access as soon as the user grants it for the next turn.

### Stopping the Turn

Hold `resumed_at`, then the database connection, for all of these steps. This is the order `finish_turn_since` uses.

1. Save the mode, if the call changes it. A failure stops nothing.
2. Find the turn and check that it is outdated against the mode now in effect. If there is none, skip to step 4.
3. Set `mode_restart` on the turn, and mark the member as reopened by inserting into the `resumed_at` map already held. Do not call `mark_resumed`, which takes that lock itself, and do not set `wake_now`.
4. End the grant, if the call changes the mode.
5. Cancel the turn found in step 2.

Holding both locks to the end means that the old turn cannot settle, and the next one cannot be admitted, before step 5.

`finish_scheduled_turn` begins by setting `settling` and removing the turn from the Full access grant, under the database connection. From then on, ending the grant cannot cancel a turn whose reply is being posted.

### Settling the Stopped Turn

The turn reports its end only after its process has exited, or 5 seconds after the kill signal, with a warning in the log. The scheduler keeps the member's slot and writer lock until then.

User messages the turn had read become pending again (C7). `settle_task_turn` reads `mode_restart` and then decides, in its existing transaction:

| Executing task | Task | Agent is woken by |
| --- | --- | --- |
| Cancelled, blocked or closed by someone else | Unchanged | Nothing, unless a user message is pending |
| Changed by the agent in this turn | Unchanged, including a wait or a harness gate | The continue notice |
| Any other open task | Queued again (C8) | The "Resuming task" message, which ends with the warning below |
| No executing task | | The continue notice |

The continue notice is a Hub event that wakes only this member:

> Turn stopped to apply a new permission mode. Claude continues in the same session. The last action may be incomplete, so check its result before repeating it.

It names no mode, because the mode can change again before the next turn starts. If no session ID was saved, the second sentence is "Claude continues in a new session, because none was saved yet."

The Hub recognizes the notice by its opening words, no sender, and kind `event`, as `is_grant_notice` does. An agent cannot post such a message, and the rule survives a Hub restart.

The restart does not count as a failed attempt, retry other failed tasks, clear a usage limit, or cancel a **Send now** answer run.

Restart clears `mode_restart` and marks a pending continue notice as delivered. Moving the Master role after a usage limit does the same for the old Master, because its user requests go to the new one. If the turn is still stopping, the requests it had read move too. When the user picks another Master, no request moves, so the notice stays.

### Session ID and Size

Read the ID from Antigravity's `init` event and from `thread.started` of `codex exec` while the turn runs. Save an ID, at this and every existing save point, only while holding the database connection and only if the turn's own cancel token is not cancelled. Restart cancels the turn under that connection before it replaces the session. Comparing the stored session is not enough, because a first turn and a restarted Codex or Antigravity member both have none.

A stopped turn records its session size the way a timed-out turn does, for the ID saved during the turn. Otherwise each stop would delay the switch to a new session.

### Desktop App

| State | Composer |
| --- | --- |
| No agent works, or only read turns run | As today |
| A turn is outdated | "Claude is still running in Auto." with an **Apply now** button. Its description is "Stops the current step and continues in the same session." |
| Request in flight | The button is disabled and reads "Applying…" |
| Request failed | The error, in the existing alert line. The button stays. |
| `restarted` is false | Reload the room. The hint disappears because the turn has ended. |

For a turn without a stored mode, the hint says "in the earlier settings" instead of "in Auto". While a Full access turn runs, the **Auto** option in the menu says "Stops the current step and continues in Auto." **Revoke Full access** says "Stops the running turn." The line "Permission mode changes apply to the next turn." is hidden during that turn, because leaving Full access reaches it at once.

The app sends `continue_turn` when the user chooses **Auto** while Full access is on.

## Cases

"Stopping" is from Apply now until the turn settles. "Stopped" is from then until the next turn is admitted.

| ID | Event | State before | Result | Test |
| --- | --- | --- | --- | --- |
| K1 | Apply now | Write turn in Auto, Full access granted, chat request | Turn stops. The next turn has the same session, the same request, write access and Full access. Stored mode and grant are unchanged. | `apply_now_continues_a_chat_turn_with_full_access` |
| K2 | Apply now | Same, with an executing task | The task is queued again and continues with Full access. One wake, which includes the warning. | `apply_now_continues_a_task_turn` |
| K3 | Apply now | Turn woken only by a permission grant notice | The continued turn still writes | `apply_now_keeps_write_access_without_a_user_message` |
| K4 | Choose Auto | Full access turn | Grant ends, turn stops and continues in Auto. No "send a new message" notice. | `choosing_auto_continues_the_full_access_turn` |
| K5 | Revoke Full access | Full access turn | As today: stops and waits for the user | `revoking_full_access_does_not_run_the_turn_again` |
| K6 | Apply now | Only read turns, or modes match | `restarted: false`. Nothing stops. | `apply_now_leaves_read_and_current_turns_alone` |
| K7 | Apply now twice | Stopping | The second returns `false`. One notice. | `a_second_apply_changes_nothing` |
| K8 | Apply now | Turn settling | `false`. The reply stays and the request does not run again. | `apply_now_does_not_restart_a_settling_turn` |
| K9 | Choose Auto or Revoke | Full access turn settling | The mode changes and the grant ends. The reply stays, with no revoke notice. | `ending_the_grant_keeps_a_settling_reply` |
| K10 | Choose Auto | Only a read turn or an Auto turn runs | Auto is saved and the grant ends. No turn stops. | `choosing_auto_always_ends_the_grant` |
| K11 | Turn succeeds | Stopping | The reply is discarded and the request continues, as Resume does today | `a_reply_after_apply_now_is_discarded` |
| K12 | Turn fails or times out | Stopping | No failure event and no retry wait | `a_failure_after_apply_now_is_not_reported` |
| K13 | Apply now | Permission card open, room has a stored mode | The card expires. The agent asks again only if the new mode requires it. | `apply_now_expires_the_open_card` |
| K14 | Apply now | Permission card open, no stored mode when the turn began | The card stays open, as after any ended turn today. A later **Allow** wakes the agent again. | `apply_now_keeps_a_legacy_card` |
| K15 | User sends a message | Stopping or stopped | The continued turn receives it with the earlier request | `a_message_during_apply_now_joins_the_continued_turn` |
| K16 | Resume | Stopping or stopped | One continued turn, which receives both notices | `resume_during_apply_now_runs_one_turn` |
| K17 | Restart | Stopping or stopped | New session, no continue notice. Pending user messages and a queued task still run. | `restart_discards_the_continue_notice` |
| K18 | User cancels the task or marks it done, or the Master cancels it | Stopping | The task keeps that state and nothing wakes the agent for it, even if the agent had reported on the task before | `a_task_closed_by_someone_else_does_not_continue`, `a_task_the_master_cancels_does_not_continue` |
| K19 | Agent had reported the task done | Apply now | The task stays done and dependent tasks start without a linked result, as after Resume today. The notice wakes the agent to finish its reply. | `a_finished_task_is_not_queued_again` |
| K20 | Agent had set the task to waiting, or a harness gate holds it | Apply now | The wait and the saved completion stay. The notice wakes the agent. | `apply_now_keeps_a_reported_wait`, `apply_now_keeps_a_held_completion` |
| K21 | A read-label task is assigned to the member | Stopping | The next turn executes that task read-only, without Full access, even if it also receives the notice | `a_continue_notice_does_not_widen_a_task_turn` |
| K22 | Full access revoked | Stopped | The next turn runs in the stored mode | `the_continued_turn_uses_the_mode_at_admission` |
| K23 | Another writer takes the lock, no free slot, or low memory | Stopped | The continued turn waits, with today's notices | `the_continued_turn_waits_for_the_writer_lock` |
| K24 | Continued turn fails | Running | As for any failed turn today. A notice it had already read does not return, like a grant notice. | `a_failed_continued_turn_follows_the_retry_rules` |
| K25 | Usage limit reached, member is not Master | Continued turn running | As for any turn today | Existing quota tests |
| K26 | Master role moves after a usage limit | Stopping or stopped | The new Master gets the user requests. The old one gets no continue notice. Its own queued task stays with it. | `a_handoff_discards_the_continue_notice` |
| K27 | Member removed or room deleted | Stopping or stopped | No continued turn. The grant ends with the last eligible writer, as today. | `a_removed_member_does_not_continue` |
| K28 | Labels changed | Stopped | A task turn follows the task's label. A turn woken by the notice still writes. | `label_changes_do_not_remove_the_continued_access` |
| K29 | Hub stops | Stopping | Full access ends and no notice was posted. Startup recovery handles the turn as any interrupted one. | `a_hub_stop_during_apply_now_recovers_the_turn` |
| K30 | Hub stops | Stopped | Full access ends. The notice still wakes the agent, and the turn writes in the stored mode. | `a_continue_notice_survives_a_hub_restart` |
| K31 | Apply now | First turn of an Antigravity or `codex exec` session, ID already reported | The next turn resumes that session | `a_cancelled_first_turn_keeps_its_session` |
| K32 | Apply now | Same, no ID reported | New session, and the notice says so | `apply_now_without_a_session_says_so` |
| K33 | Session passes its token limit | Stopped | The next turn starts a new session with a briefing, as today. The stopped turn's size counts. | `a_cancelled_first_turn_keeps_its_session` |
| K34 | Apply now | Strix runs a reviewed command, skill script or MCP call for the turn | It is cancelled with the turn | `apply_now_stops_hub_side_work` |
| K35 | Room without a stored mode changes to Auto | Write turn running | Nothing stops. The turn is outdated, so Apply now is offered. | `a_legacy_turn_is_outdated_after_choosing_auto` |
| K36 | Project folder moved | Stopping | Refused, because a turn is registered | Existing folder tests |
| K37 | Project folder moved | Stopped | The next turn starts a new session in the new folder, as after any move today | `a_folder_move_before_the_continued_turn_starts_a_new_session` |
| K38 | Apply now without the owner key | Current mode is Full access | Refused. Nothing stops. | `apply_now_to_full_access_needs_the_owner_key` |
| K39 | Process ignores the stop | Stopping | The next turn waits for its exit, for at most 5 seconds | `a_cancelled_first_turn_keeps_its_session` |

Crossed out: **Retry** acts only on a failed or blocked task. Apply now creates neither, and retrying a task that someone blocked while stopping is a new assignment as today. A write turn in another room is not touched, because the mode belongs to one room.

## Invariants

| ID | Invariant | Test |
| --- | --- | --- |
| I1 | A turn runs with Full access only if the grant is active at its admission and at its launch. | K22, K30, `changing_mode_cancels_full_access_before_another_launch` |
| I2 | Apply now never grants Full access or changes the stored mode. | K1, K6, K35 |
| I3 | A continued turn starts only after the stopped provider process has exited, or 5 seconds after its kill signal. | K39, `the_agent_loop_continues_the_stopped_turn_in_the_new_mode` |
| I4 | One Apply now posts at most one continue notice and leads to one continued turn, plus the normal retries of a failed turn. | K7, K16, K24 |
| I5 | A turn that is settling is never cancelled or restarted by a mode change. | K8, K9 |
| I6 | A continue notice gives write access only to a turn without an executing task. Only a stopped write turn produces one. | K3, K6, K21 |
| I7 | Apply now never reopens a task that the agent, the Master or the user closed, blocked or set to waiting. | K18, K19, K20 |
| I8 | Revoke Full access never continues a turn by itself. | K5 |
| I9 | A cancelled turn never changes the member's CLI session ID. | `a_late_session_id_does_not_undo_a_restart` for `codex exec` and Antigravity, `a_cancelled_app_server_turn_does_not_undo_a_restart` for Codex App Server |
| I10 | An Apply now that leads to Full access comes from the desktop app. | K38 |

## Risks

- A stopped command can leave partial changes, such as half of a migration or a push whose result is unknown. The notice tells the agent to check first. It cannot undo the action.
- The agent can repeat an action that had already finished. Full access makes such a repeat run without a card.
- I3 covers the provider process. A reviewed command or skill script that Strix runs is killed at the same moment, but nothing waits for its exit, as with every stop today.
- The continued turn spends tokens to pick up its context.
- C13 was checked on Linux only, with the CLI versions below. An update of a CLI can change it.

## Implementation Order

1. Done: session IDs and sizes of stopped turns (K31, K33, I9), and the wait for the process to exit (K39). This also fixes Resume and Restart.
2. Done, see [Live Check](#live-check): check C13 in a disposable project. For each provider, stop a turn during a command with Resume and change the mode before the next turn starts, in both directions. For Codex this covers the crossing between App Server and `codex exec`.
3. Done, in [mode_restart.rs](../../crates/hub/src/agents/mode_restart.rs): the two flags, stopping, settling, the continue notice, and both API calls.
4. Done, in [PermissionModeHint.tsx](../../src/components/workspace/chat/PermissionModeHint.tsx) and [PermissionModeMenu.tsx](../../src/components/workspace/PermissionModeMenu.tsx): composer button and menu text.
5. Done: the shipped rules are in [Permissions](../domain/permissions.md#change-the-mode-during-a-turn) and [Agent Execution](../domain/agent-execution.md#continue-in-a-new-permission-mode), and the decision is in [Design Decisions](decisions.md#rooms-roles-and-permissions).

No schema change is needed.

### Live Check

On 2027-01-01 each provider read a random word from a file and was killed during its next action. The file was then deleted, and the session continued in the other mode. Each one wrote the right word, and the session ID stayed the same.

| Provider | Auto to Full access | Full access to Auto | Run through |
| --- | --- | --- | --- |
| Claude Code 2.1.358 | Passed | Passed | The Hub: `live_continue_claude_from_auto` and `live_continue_claude_from_full_access` |
| Codex 0.180.0 | Passed | Passed | The Hub: `live_continue_codex_from_auto` and `live_continue_codex_from_full_access` |
| Antigravity 1.6.7 | Passed | Passed | `agy` directly, with the mode flags the Hub passes. In Auto it was stopped while it wrote files, because it denied the shell command on this machine. |

The check also found a side effect of any stop, today's Stop included. A Codex turn in Auto that is killed during a shell command leaves empty `.git`, `.codex`, `.aws` and `.agents` folders in the project where they did not exist, and in `/tmp`. They appear to be mount points of its sandbox, which it has no chance to remove. An empty `.git` makes `project_starts_programs` take the folder for a repository root. The stopped turn in Full access left none. **Apply now** makes this more common, so the Hub now [removes the ones in the project](../domain/agent-execution.md#resume-restart-and-remove). The live Codex tests check that none are left. Those in `/tmp` [stay](decisions.md#remaining-limits).

After step 5, the composer ran in a browser against a separate Hub with its own data folder. Claude Code and Codex each worked through a long file task in Auto. **Apply now** moved the turn to Full access, and choosing **Auto** moved it back. Each agent kept its session ID, continued at the next missing file and finished the task, and nothing asked for a second message. Codex also wrote down a word from a file that was deleted right after the first stop. The packaged desktop window and Antigravity through the Hub were not part of this check.

The Hub tests are in [live.rs](../../crates/hub/src/agents/providers/review_rpc/live.rs) and are ignored by default, because they use signed-in accounts.

## Open Questions

| Question | Recommendation | Decides | Answer |
| --- | --- | --- | --- |
| Q1. Does choosing **Auto** during a Full access turn continue the turn in Auto? | Yes. **Revoke Full access** stays as the way to stop it. Otherwise Apply now works only towards Full access. | Requester | Yes (2027-01-01) |
| Q2. Does **Apply now** ask for confirmation? | No. The button says that it stops the current step, and Full access was already confirmed. | Requester | No (2027-01-01) |
