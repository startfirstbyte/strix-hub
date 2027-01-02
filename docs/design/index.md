# Design

Use this index to distinguish recorded decisions and their implementation status from proposals still under consideration.

## Decision Record

- [Design Decisions](decisions.md) tracks product and architecture decisions, their implementation status, and remaining limits.
- [Screen Transition](view-transition.md) specifies the animation between top-level screens.

## Draft Proposals

- [General Chat Proposal](general-chat-proposal.md) lets New Room open a chat that belongs to no project, in a scratch folder of its own.
- [Skill Management Proposal](skill-management-proposal.md) describes adding, enabling, and disabling skills for Claude Code and Antigravity.
- [Parallel Provider Execution Proposal](parallel-provider-execution-proposal.md) describes the logical architecture for measuring task waits and running independent provider work in parallel ([#232](https://github.com/startfirstbyte/strix/issues/232)).
- [Automatic Handoff Proposal](task-handoff-proposal.md) describes handing over the Master role on a usage limit and the open tasks of a removed member.
- [Room Worktree Proposal](room-worktree-proposal.md) lets New Room create a Git worktree, so two rooms of one project can write at the same time.
- [Waiting Reply Proposal](waiting-reply-proposal.md) sends a queued message to a separate read-only run of the agent.
- [Turn Lane Proposal](turn-lane-proposal.md) starts every chat turn read-only, lets the agent ask for write access, and lets it edit a skill with approval.
- [Apply Permission Mode Now Proposal](apply-permission-mode-now-proposal.md) stops a running write turn and continues it in the same session with the room's new permission mode.
- [Local MCP Gateway Proposal](mcp-local-gateway-proposal.md) lets the Hub connect to local MCP servers and offer their tools to every provider under one policy ([#15](https://github.com/startfirstbyte/strix-hub/issues/15)).
