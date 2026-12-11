---
type: Reference
title: Rooms and Chat
description: Room membership, message routing, inboxes, and context packs.
tags: [ddd, rooms, messaging]
status: stable
generated: { by: codex/gpt-6, at: "2026-12-11T13:54:16Z" }
sources:
  - id: hub
    resource: https://github.com/startfirstbyte/strix/blob/7d19a70e30e86b4b1dfd0cf73e10d451fbf92dc0/crates/hub/src/hub.rs
    title: Room, member, message, and routing logic
---

# Rooms and Chat

| Term | Meaning |
|---|---|
| Room (`Room`) | The record that holds a conversation and its members. It uses the `roles` or `labels` flow. |
| Member (`Member`) | An agent in a specific room. The Hub issues a `member_key` to identify it over MCP. |
| Master | The member that coordinates the room. A `labels` room stores `master_member_id` and a `roles` room identifies the member by the Master role. |
| Message and Inbox | `messages` stores the conversation. `inbox` records delivery to a member and can mark a message as a wake-up. |

**Rules.** A mention, reply, or handoff can wake the relevant member. An unaddressed user message goes to the Master and can wake the whole room when there is no Master. A `labels` room has at most one active member per provider. `hub_history` rereads messages while preserving the delivery state and read position.[^hub]

**Code path.** `POST /api/rooms/{code}/messages` calls `say` in the [HTTP API](../../crates/hub/src/transport/api.rs), then `Hub::post_user_with_attachments` in the [Hub](../../crates/hub/src/hub.rs). [Agent Execution](agent-execution.md) consumes the wake-up and passes its final reply to `post_reply_since`. `post_turn_reply` skips empty or duplicate replies, replies from stopped turns, and replies from members who have left. A reply is capped at 6,000 tokens. A response to a turn triggered by another agent or assigned work can also wake the Master, subject to routing rules.[^hub]

**Consistency boundary.** `post_turn_reply` writes the message, plan link, and inbox records in one transaction. If the sender exceeds the hourly limit, the Hub can still record the accepted message with wake-ups muted. See `plain_user_message_wakes_only_the_master`, `post_with_reply_to_wakes_the_author_of_that_message`, and `muted_turn_reply_keeps_inbox_rows_and_is_atomic` in [hub.rs](../../crates/hub/src/hub.rs).[^hub]

[^hub]: [hub.rs](../../crates/hub/src/hub.rs) writes messages, selects recipients, and maintains the inbox.
