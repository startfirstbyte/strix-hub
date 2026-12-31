---
type: Design
title: Turn Lane Proposal
description: Let an agent ask for write access for a user's request, start every chat turn read-only, and edit a skill after the user allows it.
tags: [scheduler, turns, permissions, skills, inbox, tasks]
status: draft
---

# Turn Lane Proposal

A user chat turn starts as a read turn, so it does not wait for the writer lock. When the request needs a file change or a command, the agent calls `hub_request_write`, and the Hub runs the request again as a write turn. An agent can also change an existing skill with `hub_skill_edit`, which saves only after the user allows it.

All steps of the [implementation order](#implementation-order) are implemented, so Current Rules describe the code before them. Shipped behavior is in [Agent Execution](../domain/agent-execution.md#turn-scheduling-timeouts-and-retries) and [Permissions](../domain/permissions.md#write-access).

Facts come from `main` at `05bc2d8`. "Yes" under Verified means read in the source. Nothing was run. Antigravity and Codex reviewed the first draft on 2026-12-31, and this draft includes their findings. The user approved it on 2026-12-31 with the answers in [Open Questions](#open-questions).

## Request

> Tôi chỉ yêu cầu chỉnh sửa skill nhưng phải đợi agent xử lý xong đây là điều khá vô lý

> Tôi muốn có mcp để agent tự kích hoạt và chọn gate 1 cách thông minh rất nhiều sự khó dùng trong strix hub không được thuận tiên

> Agent tự chọn luồng chạy (đọc hoặc ghi) qua MCP, kèm đề xuất sửa skill có sẵn

> Rõ ràng tôi cấp quyền rồi mà claude vẫn hỏi

> Cho xin quyền ghi trên task chỉ đọc, chat luôn đọc trước

## Goals and Non-Goals

| Goal | Non-goal |
| --- | --- |
| A chat request that changes no file does not wait for the writer lock. | Locking single files. |
| The agent decides whether its request needs write access. | Write access for a turn that no user chat message or grant woke. |
| A user's direct request can be carried out while a read-only task waits for the user. | Changing access for turns woken by another agent. |
| An agent can change an existing skill that is on, with the user's approval. | An agent changing a skill that is off or archived, turning one on, or changing its documents. |
| No chat turn holds the writer lock before the agent needs it. | New tools for read turns, such as a shell or web search. |

A read turn is narrow. Claude gets `Read`, `Grep`, `Glob` and the Hub tools. Codex runs in a read-only sandbox without external MCP servers. Antigravity denies commands, file writes and web access. A request that needs a command or the web still has to wait.

## Current Rules

| ID | Rule | Source | Verified |
| --- | --- | --- | --- |
| C1 | A turn with no executing task writes when a user chat message or a permission grant woke it, and reads otherwise. | `label_turn_access` in [scheduler.rs](../../crates/hub/src/agents/scheduler.rs) | Yes |
| C2 | A turn with an executing task writes only when the task's label writes code or is built-in Testing or Design. | The same function | Yes |
| C3 | A user message makes a task that waits for the user the executing task, so C2 decides the access of the reply. | `capture_turn_start` in [turns.rs](../../crates/hub/src/hub/turns.rs) | Yes |
| C4 | Full access applies only to a write turn. | `begin_full_access_turn` in [full_access.rs](../../crates/hub/src/permissions/full_access.rs) | Yes |
| C5 | A member has one open task. Its next task stays `todo` until that one closes. | [dispatch.rs](../../crates/hub/src/tasks/dispatch.rs) | Yes |
| C6 | A write turn waits while another write turn holds the lock of its room or Git working tree. | `writer_lock_holder` | Yes |
| C7 | A successful turn delivers the messages it started for and read. | `settle_turn_inbox` | Yes |
| C8 | The briefing's "Code write access" line follows the running turn's access and appears only in a full briefing. | [briefing.rs](../../crates/hub/src/hub/briefing.rs) | Yes |
| C9 | Only the desktop app edits a skill, except that an agent can add a script after the user allows it. | [Skills Library decisions](decisions.md#skills-library) | Yes |
| C10 | An Antigravity process starts the project's own MCP servers, hooks and plugins outside its deny list. | [Waiting Reply Proposal](waiting-reply-proposal.md) | Live test on 2026-12-24 |

C2, C3 and C5 together caused the reported case. Task #92 (Planning) waited for the user. Each message from the user resumed it as a read turn despite Full access, and task #96 (Code), which held the requested change, stayed `todo`.

## Design

### Read-first chat turn

`admit_agent_turn` computes access as today. It changes the result to read only when **all** of these hold.

- The computed access is write and the turn has no executing task.
- A user chat message woke the turn, and no permission grant did.
- No message that woke the turn has a write request.
- The member is not Antigravity in a folder where `project_starts_programs` is true (C10).

Such a turn is a read-first turn. One function sets `turn.access`, `job.can_write` and `job.turn_access` together, before the slot check and the Full access registration.

The briefing, `writer_hint` and `permission_hint` say that this turn is read-only and why, and that it must call `hub_request_write` for a file change or command instead of sending a proposal to the Master.

### `hub_request_write(member_key, reason)`

Accepted in a turn that is read-only and that a user chat message woke: a read-first turn, or a task turn that C2 made read-only. It needs no approval. It sets `write_requested` on the running turn. When that turn succeeds, the Hub records the member and each user message the turn handled in `Hub::write_requests`, an in-memory set. A second call changes nothing. It is rejected after the turn created a plan with `hub_tasks`, and `hub_tasks` is rejected after it, so the second run cannot plan the same work twice. It posts no event. The result tells the agent to change nothing, say what it will do, and end the turn.

When a turn with `write_requested` succeeds, the user requests it handled become pending again. Admission of a turn that any of those messages woke gives write access, so it waits for the lock as today. The set is keyed by member and message. After a Master handoff commits, the Hub clears the former Master's entries before releasing the database lock. If the same message returns to that member, it starts read-only again.

The Hub marks requests for another turn by negating their inbox `turn_read_mark` before acknowledging `hub_request_write`. Later reads and turn settlement keep this marker in the transaction that records delivery. On startup the Hub reopens these requests before reporting interruptions, even if the agent already posted a reply. The in-memory write request is lost on restart, so the agent asks again.

Plan creation and write requests both check for conflicts under the database lock before changing state. Only one can succeed in a turn.

### `hub_skill_edit(member_key, skill_id, name, description, instructions)`

Each of `name`, `description` and `instructions` is optional, and at least one must differ. The agent must load the skill with `hub_skill` in the same turn, and the edit is based on that revision. Documents and scripts stay as they are. The Hub checks the loaded revision list before looking up the skill. All unloaded IDs receive the same guidance, including unknown IDs.

The Hub checks for an identical pending skill edit, script run or script addition under the same lock it uses to insert the card. If Claude Code intercepts `hub_skill_edit`, its permission record retains only `skill_id` from the input.

The card (`tool_name` `SkillEdit`) shows the old and new name and description and the changed lines of the instructions. It opens in every permission mode, never accepts **Always**, and saves no rule. Read turns are allowed, because no project file changes. Skill instructions are Markdown that nothing executes, so the shell risk check (`is_dangerous`) does not apply, as with `hub_skill_propose`.

**Allow once** saves what the card showed. In the same transaction the Hub refuses it when the skill is at another revision, archived, or off. The desktop app can still edit a skill that is off.

`decide_provider_action` in [decision.rs](../../crates/hub/src/permissions/decision.rs) treats `SkillEdit` like an MCP call, because the Hub runs it: it allows the decision in a read turn, puts only the first card line in the room event, and sets no `delivery`.

## Changes

| Rule | Becomes | Depends on the old rule |
| --- | --- | --- |
| C1 | A chat turn reads first. | Tests that queue a writer with a chat message. The queued notice and **Send now** for chat requests now appear after `hub_request_write`. |
| C2 | A turn woken by a message with a write request writes. | `label_turn_access` stays the label rules; admission applies the new rules after it. |
| C7 | A turn with `write_requested` does not deliver its user requests. | `report_unanswered_requests` must not report them. |
| C8 | The line names `hub_request_write` when the turn can request it. | `writer_hint` and `permission_hint` in [providers/mod.rs](../../crates/hub/src/agents/providers/mod.rs). |
| C9 | An agent can also change name, description and instructions after the user allows it. | `begin_live_approval`, `decide_provider_action`, `PermissionCard.tsx`, Hub instructions in `mcp.rs`. |

## Writers of the Affected State

| State | Writers | Change |
| --- | --- | --- |
| Turn access | `admit_agent_turn`, tests in [reviewed_command.rs](../../crates/hub/src/transport/mcp/reviewed_command.rs) | Only admission applies read-first and the override. |
| `inbox.delivered_at` | `settle_inbox_through`, `finish_agent_turn`, `commit_answer_run`, `reopen_read_messages` and `forward` in [master.rs](../../crates/hub/src/hub/master.rs), [members.rs](../../crates/hub/src/hub/members.rs) | `finish_agent_turn` gets one more outcome: redeliver after success. |
| `skill_revisions` | `create`, `propose`, `edit_skill`, script add | `hub_skill_edit` adds one writer with the extra enabled check. |
| Schema | | No change. |

## Cases

"Read-first" is a chat turn that C1 would let write and that starts read-only. Scheduler tests are in `agents/scheduler/tests.rs` and skill tests in a new `skills/edit/tests.rs`.

| ID | Event | State before | Result | Test |
| --- | --- | --- | --- | --- |
| K1 | Chat request | Lock free | Read-first turn, no lock taken | `a_chat_turn_reads_first` |
| K2 | Chat request | Another room or teammate writes | Read-first turn starts at once | `a_blocked_chat_turn_starts_as_a_read_turn` |
| K3 | Read-first succeeds, no request | | Request delivered | `a_read_first_answer_delivers_the_request` |
| K4 | Turn succeeds after `hub_request_write` | | Request pending, next turn writes and waits | `a_write_request_queues_the_same_message` |
| K5 | Read-first fails, times out, or hits a usage limit | | Its user messages get a write request, so the retry waits as today. After a handoff the new member starts without one. | `a_failed_read_first_turn_retries_as_a_writer` |
| K6 | Stop, during a read-first turn or while waiting to write | | As a stopped turn today | `a_stopped_read_first_turn_delivers_nothing` |
| K7 | Resume or Restart during a read-first turn | | Requests redelivered as today | `a_restart_redelivers_the_request` |
| K8 | User sends a message during a read-first turn | | Read in this turn or pending, as today. A later `hub_request_write` includes it if it was read. | `a_follow_up_is_redelivered_with_the_request` |
| K9 | A read task or agent turn runs while a write request waits | | It keeps its own access and redelivers nothing | `another_turn_leaves_a_write_request_alone` |
| K10 | Agent mention or Hub wake | | Unchanged | `agent_and_hub_wakes_do_not_fall_back` |
| K11 | Permission grant wake | Lock held | Waits, as today | `a_grant_wake_waits_for_the_lock` |
| K12 | `hub_request_write` in a turn no user message woke, or after `hub_tasks` | | Rejected: "This turn cannot request write access." | `only_a_user_read_turn_can_request_write` |
| K13 | No free read slot | | Waits for a slot | `a_read_first_turn_waits_for_a_read_slot` |
| K14 | Antigravity in a project with programs | Chat request | Write turn, as today | `agy_with_project_programs_does_not_read_first` |
| K15 | Read-first | Full access room | No Full access for this turn | `a_read_first_turn_takes_no_full_access` |
| K16 | Hub restarts | Write request pending | The set is empty, so the request reads first again and asks again | `a_restart_forgets_write_requests` |
| K17 | User message resumes a Planning task | Task waits for the user | Read turn. `hub_request_write` gives the next turn write access for that message. | `a_user_request_on_a_planning_task_can_write` |
| K18 | `hub_skill_edit`, user allows, read or write turn | Skill loaded | New revision, room event | `an_allowed_edit_saves_a_revision` |
| K19 | User denies, or the card expires | | Nothing saved | `a_denied_edit_saves_nothing` |
| K20 | Skill edited or archived while the card waits | | Nothing saved, room event | `a_stale_edit_is_not_saved` |
| K21 | Skill turned off while the card waits | | Nothing saved, room event | `disabling_a_skill_while_approval_waits_rejects_the_edit` |
| K22 | Turn stops or Hub restarts while the card waits | | Card expires, nothing saved | `a_stopped_turn_drops_the_edit` |
| K23 | Skill not loaded, off, or archived | | Rejected: load it with `hub_skill` | `an_edit_needs_a_loaded_skill` |
| K24 | Invalid field, hidden character, or no change | | Rejected before any card | `an_invalid_edit_opens_no_card` |
| K25 | Instructions that quote a shell command such as `rm -rf` | | Card opens and can be allowed | `an_edit_with_command_text_can_be_allowed` |
| K26 | Card longer than `MAX_INPUT_JSON_BYTES` | | Rejected: make smaller edits | `an_oversized_edit_is_rejected` |
| K27 | Two agents edit one revision | | The first allowed edit saves, the second is K20 | `a_stale_edit_is_not_saved` |
| K28 | The read profile of a read-first turn cannot be prepared, as with Claude and an API key | | No failure and no reply. The request runs as a write turn. | `a_read_first_turn_without_a_read_profile_writes` |
| K29 | Master A hands a request to B and receives it back | Original message ID | A reads first | `a_master_that_gets_the_request_back_reads_first_again` |
| K30 | Hub stops after a write request, including after a reply | Turn unfinished | Reopen the request on startup | `a_hub_stop_after_a_write_request_keeps_the_request` |
| K31 | Identical skill action | Card pending | Refuse the duplicate | `an_identical_skill_card_is_not_opened_twice` |
| K32 | Claude asks or denies a skill edit | | Record only the skill ID | `claude_permission_records_of_a_skill_edit_have_no_skill_text` |

Crossed out: **Retry**, **Mark done** and **Cancel** act on a task, and a write request belongs to a message. Labels changing does not affect a chat turn. Low memory delays every turn before access is computed.

## Invariants

| ID | Invariant | Test |
| --- | --- | --- |
| I1 | A turn gets write access only if the rules at `05bc2d8` give it, or a user chat message that woke it has a write request. | K10, K11, K12, K17 |
| I2 | A read-first turn holds no writer lock, write slot or Full access, and has read-turn permissions. | K2, K15 |
| I3 | At most one write turn runs per room and working tree. | `rooms_on_one_working_tree_take_turns_writing` |
| I4 | After K4, no request the turn handled stays delivered. | `a_write_request_queues_the_same_message` |
| I5 | A turn woken by a message with a write request is not read-first. | `a_waiting_writer_does_not_read_first_again` |
| I6 | A skill changes only after an allowed card, to the text on that card, with the same documents and scripts, and only while it is on. | K18 to K22 |

## Risks

- Every chat request that edits a file or runs a command costs one more provider turn, even when no one holds the lock.
- Every chat turn now starts in its provider's read-only profile. When that profile cannot be prepared, K28 runs the request as a writer without a failure. A Codex profile that fails after its process starts is K5.
- A read-first turn reads a working tree that another agent is changing, as review turns do today.
- A short answer to a Planning question can lead the agent to change files. The user sent the message, but the plan said Planning.
- A skill edit card holds a turn slot for up to the approval wait.
- The read profile of each provider was not tested live with these two tools.

## Implementation Order

1. Scheduler: read-first turns, write requests, `hub_request_write`, redelivery, prompt and briefing text (K1 to K16).
2. Read-only task turns (K17).
3. Skills: `hub_skill_edit`, its card and decision path, and the desktop card title (K18 to K27).
4. Move shipped rules to [Agent Execution](../domain/agent-execution.md) and [Permissions](../domain/permissions.md), and record the decisions.

## Open Questions

| Question | Recommendation | Decides | Answer |
| --- | --- | --- | --- |
| Q1. Does a chat turn always read first, or only when the lock is held? | Claude: only when it is held. Codex: always read first. | Requester | Always read first (2026-12-31) |
| Q2. Does a skill edit ask with a card during the turn, or wait as a draft in Skills? | A card. It reuses the script-add flow and needs no schema change. | Requester | A card (approved with Q1 and Q3) |
| Q3. Can a user's message on a read-only task get write access through `hub_request_write`? | Yes. It gives the message the access it has when no task is open. | Requester | Yes (2026-12-31) |
