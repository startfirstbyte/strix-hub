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

- `plain_user_message_wakes_only_the_master` covers where an unaddressed user message goes.
- `post_with_reply_to_wakes_the_author_of_that_message` covers wake-ups from replies.
- `muted_turn_reply_keeps_inbox_rows_and_is_atomic` covers inbox records when wake-ups are muted.
- `removing_master_forwards_pending_user_requests_and_notices_when_empty` covers requests that wait for a removed Master.
- `removing_a_mentioned_member_notices_its_pending_user_requests` covers requests that name a removed member.
- `briefing_clips_oversized_wake_message_instead_of_omitting_it` covers a wake message larger than the budget.
- `repeated_final_reply_wakes_master_without_duplicating_message` covers a repeated final reply.

See the [Hub tests](../../crates/hub/src/hub/tests.rs).

[^hub]: [messages.rs](../../crates/hub/src/hub/messages.rs) writes messages, selects recipients, and maintains the inbox.
