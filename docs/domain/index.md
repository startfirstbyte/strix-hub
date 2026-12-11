# Strix Domain Map

Start below when investigating behavior. If you already have a file open, use the [repository map](../architecture/technical-spec.md#2-repository-map).

| Domain area | Question it answers |
|---|---|
| [Rooms and Chat](rooms-and-chat.md) | Who is in the room, who receives the message, and who wakes up? |
| [Work Planning](work-planning.md) | Which task is ready to dispatch, and which result does the dependent task receive? |
| [Agent Execution](agent-execution.md) | When does a turn run, which CLI session does it use, and what happens to its result? |
| [Permissions and Approval](permissions.md) | Which member can write files, and which turn does an approval affect? |
| [Project Resources](project-resources.md) | How does a room use files, canvas, and Git or PR state from its project? |

These areas share one `Hub` and SQLite database. A file such as `transport/api.rs` handles requests for several areas. Follow the specific route handler to find the relevant business rule.

```mermaid
flowchart LR
    Rooms[Rooms and Chat] -->|Wake in inbox| Execution[Agent Execution]
    Tasks[Work Planning] -->|Dispatch through inbox| Rooms
    Execution -->|Final reply| Rooms
    Execution -->|Turn result and message ID| Tasks
    Execution -->|Write policy and approval request| Permissions[Permissions and Approval]
    Rooms -->|Message attachment| Resources[Project Resources]
    Resources -->|PR event| Rooms
```

The arrows show information flowing through the Hub. Work Planning dispatches a task through the room inbox, which wakes Agent Execution. After the turn, the Hub posts the reply, then uses the turn result and message ID to settle the task.
