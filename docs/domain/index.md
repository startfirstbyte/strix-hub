# Strix Domain Map

Use this map to find the business rule that governs a behavior. To start from a known source file, use the [repository map](../architecture/technical-spec.md#2-repository-map).

## Find a Domain Rule

| Domain area | Question it answers |
|---|---|
| [Rooms and Chat](rooms-and-chat.md) | Who is in the room, who receives the message, and who wakes up? |
| [Work Planning](work-planning.md) | Which task is ready to dispatch, and which result does the dependent task receive? |
| [Agent Execution](agent-execution.md) | When does a turn run, which CLI session does it use, and what happens to its result? |
| [Permissions and Approval](permissions.md) | Which member can write files, and which turn does an approval affect? |
| [Project Resources](project-resources.md) | How does a room use files, canvas, and Git or PR state from its project? |

## Follow Work Across Domains

1. Work Planning dispatches a ready task through the room inbox. Rooms and Chat records delivery and wakes Agent Execution.
2. Agent Execution runs the turn with the write policy and in-turn decisions from Permissions and Approval.
3. The Hub posts the final reply in Rooms and Chat, then passes the turn result and message ID to Work Planning to settle the task.

Project Resources stores attachments referenced by chat messages and reports pull request changes as room events.

The domains share one `Hub` and SQLite database. A file such as `transport/api.rs` handles requests for several areas. Start with the specific route handler when tracing a rule from the API.
