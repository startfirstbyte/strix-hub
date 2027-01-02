---
type: Reference
title: Rooms and Chat
description: Room membership, message routing, inboxes, and context packs.
tags: [ddd, rooms, messaging]
status: stable
generated: { by: codex/gpt-6, at: "2026-12-11T13:54:16Z" }
sources:
  - id: hub
    resource: https://github.com/startfirstbyte/strix/tree/125f68e4717112136debb6f2f8b6a6fdf59110d9/crates/hub/src/hub
    title: Room, member, message, and routing logic
---

# Rooms and Chat

A `Room` holds a conversation and its members. The Hub uses each room's membership to route messages, wake agents, and record delivery.

## Membership and the Master

A `Member` is an agent in a specific room. The Hub issues each member a `member_key` to identify it over MCP. Every room is a labels room: it has at most one active member per provider, and each member holds labels that decide the work the Master assigns to it.[^hub]

The Master coordinates the room and delegates work by label. The room stores the Master as `master_member_id`.[^hub]

When the Master reaches a usage limit that resets more than 15 minutes away, or reports no reset time, the Hub moves the role to another Strix-launched member that is not out of quota or stopped, preferring the `Planning` label. User requests, plan reports, and agent messages that waited for the old Master move with it, and the note says which requests may be partly done or already have a plan. The new Master keeps the role after the limit resets, and the user cannot pick a member while it is out of quota. A rate limit or a shorter wait does not move the role. [Master handoff](../../crates/hub/src/hub/master.rs).

## Room Worktrees

A room can work in a Git worktree of its own, so its writers do not wait for a write turn in the project folder. The room stays in the same project and uses its permission rules and skills. The user chooses this per room with **New worktree** on the New Room screen; no agent creates or chooses one. [Worktrees](../../crates/hub/src/hub/worktree.rs).

- The worktree is `<parent>/<repo>.worktrees/<code>` on branch `strix/room-<code>`, started from the project folder's `HEAD`. A subfolder project works in the same subfolder. Uncommitted changes, ignored files and dependencies are not copied, and submodules are not initialized.
- Creation needs a commit that holds the project folder. `git worktree add` has 45 seconds and runs the repository's `post-checkout` hook. A creation that fails or times out leaves no room and nothing that it made.
- Every member, and every file the Hub reads or writes for the room, uses the room's work folder. Moving the project leaves the room where it is. After moving the repository, run `git worktree repair`.
- Deleting the room removes the worktree and branch only when the room has no message, its turns have exited, `HEAD` is on the room's branch at the start commit, no file is changed, untracked, ignored or hidden from `git status`, and no other project or room works inside it. Otherwise both stay on disk.
- A message that waits for a write turn of another room names that room. When the project folder can have a worktree and the waiting room has none, **Open a room in a new worktree** opens New Room with the switch on. It creates and sends nothing, and the message stays queued in its room.
- An Antigravity turn in a worktree room is denied writes to each entry at the root of the project's working tree except `.git`, because its writers otherwise edit them without asking. It can still create a new file or folder directly in that root. Full access has no rule.

## General Rooms

A **General** room is a chat that belongs to no project: `rooms.project_id` is `NULL` and `rooms.folder` holds the room's scratch folder. A room with neither, left from older data, is not a General room. The user chooses **General chat (no folder)** on the New Room screen, or uses the `+` button of the sidebar's **General** group, which stays at the bottom. [General rooms](../../crates/hub/src/hub/general.rs).

- The scratch folder is `<data_dir>-general/<code>`, a sibling of the Hub's data directory. Strix creates it with the room, never reuses an existing one, and recreates it if someone removes it while the room exists. Strix does not make it a Git repository and does not show it as a project folder.
- Uploads, pasted images, previews and `hub_attach` work there. Canvas, the project file picker, worktrees, Git and pull request tracking, `hub_review_diff`, saved project rules, and skill files read from a project are off. The header hides **Canvas** and **Room info**.
- Permission modes are those of project rooms: **Auto** by default, and **Full access** when the user turns it on. Agents can write outside the scratch folder when the mode allows it. A General room takes no writer lock against other rooms, so it can edit a repository that another room is working on.
- Approvals are live cards only, with **Allow once** or **Deny**. No card saves a rule, and `hub_permission_request` is rejected. An Antigravity action that has to leave its sandbox ends the turn as `BLOCKED` on Linux unless the room has Full access.
- Agents can use shared MCP servers only.
- A new General room takes its team and labels from the latest General room, and project rooms take theirs from the latest project room.
- Deleting the room waits for its turns and answer runs, then removes the scratch folder with the uploads in it. If a run does not exit in time or the removal fails, the folder stays and the Hub logs it. Files that agents wrote elsewhere stay.

## Message Routing and Wake-Ups

- A mention or reply can wake the relevant member. An unaddressed user message goes to the Master and can wake the whole room when there is no Master. When exactly one task of the room waits for the user's answer, the message also wakes its assignee. A task that waits for a gate decision does not count.
- A response to a turn triggered by another agent or assigned work can also wake the Master, subject to routing rules.
- `messages` stores the conversation. `inbox` records delivery to each member and can mark a message as a wake-up. `hub_history` rereads messages while preserving delivery state and read position.[^hub]
- The briefing never leaves out a message that woke the agent and is still undelivered, even if the agent already read past it. If such messages exceed the message budget, the Hub shortens them and adds the message ID and the `hub_history` call that returns the full text. [Briefing](../../crates/hub/src/hub/briefing.rs).
- When the Master is removed, its undelivered user requests move to the new Master and wake it. When another member is removed, or nobody remains, a room event replies to each request that no agent received. [Member removal](../../crates/hub/src/hub/members.rs).
- When a turn succeeds, or revoking Full access stops it, the Hub marks as delivered the messages that were in the inbox when the turn started. A wake raised after that, such as a forwarded request or a repeated final reply, stays pending and gives the agent another turn, even if its message is older. [Inbox settlement](../../crates/hub/src/tasks/dispatch.rs).

## Posting and Recording Replies

`POST /api/rooms/{code}/messages` calls `say`, which calls `Hub::post_user_with_attachments`. Agent Execution consumes the wake-up and passes its final reply to `post_reply_since`. [HTTP API](../../crates/hub/src/transport/api/rooms.rs) · [Agent Execution](agent-execution.md).

`post_turn_reply` skips empty replies, replies from stopped turns, and replies from members who have left. A final reply that repeats a message the agent already posted in the turn adds no second message, but the earlier message still wakes the Master or the member who asked under the same rules. The Hub caps a reply at 6,000 tokens. It writes the message, plan link, and inbox records in one transaction. If the sender exceeds the hourly limit, the Hub can still record an accepted message with wake-ups muted.[^hub]

## Tests

- [Worktree tests](../../crates/hub/src/hub/worktree/tests.rs) cover creation, its cleanup, deletion and the worktree offer against real Git repositories.
- [General room tests](../../crates/hub/src/hub/general/tests.rs) cover creation, uploads, the project-only features that are off, deletion of the scratch folder and the writer lock.

- `plain_user_message_wakes_only_the_master` covers where an unaddressed user message goes.
- `post_with_reply_to_wakes_the_author_of_that_message` covers wake-ups from replies.
- `muted_turn_reply_keeps_inbox_rows_and_is_atomic` covers inbox records when wake-ups are muted.
- `removing_master_forwards_pending_user_requests_and_notices_when_empty` covers requests that wait for a removed Master.
- `removing_a_mentioned_member_notices_its_pending_user_requests` covers requests that name a removed member.
- `briefing_clips_oversized_wake_message_instead_of_omitting_it` covers a wake message larger than the budget.
- `repeated_final_reply_wakes_master_without_duplicating_message` covers a repeated final reply.

See the [Hub tests](../../crates/hub/src/hub/tests.rs).

[^hub]: [messages.rs](../../crates/hub/src/hub/messages.rs) writes messages, selects recipients, and maintains the inbox.
