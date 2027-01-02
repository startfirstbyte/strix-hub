# Strix Documentation Log

## 2027-01-02

- New Room can open a [General chat](domain/rooms-and-chat.md#general-rooms) that belongs to no project. Find these rooms under **General** at the bottom of the sidebar.

## 2027-01-01

- You can now [change the permission mode during a turn](domain/permissions.md#change-the-mode-during-a-turn). **Apply now** under the message box stops the current step and continues in the same session. Choosing **Auto** while Full access is on continues the turn in Auto; **Revoke Full access** still stops it.

## 2026-12-31

- A chat request now starts [read-only and asks for write access](domain/agent-execution.md#turn-scheduling-timeouts-and-retries) only when it needs to change files, so it no longer waits behind another agent. An agent can also [change a skill](domain/permissions.md) after you allow it.

## 2026-12-29

- When an MCP server fails, **Error output** in **Connections** now shows [what the server wrote](domain/permissions.md#mcp-error-output) before it stopped.
- An agent can now [suggest an MCP server](domain/permissions.md#proposed-servers). You review it in **Connections** and type any secret yourself; nothing runs until you add it.

## 2026-12-28

- A Codex turn now waits for your answer to an approval card instead of giving up early with a small model, and [CodeGraph was checked](playbooks/workflows/connect-codegraph.md#what-has-been-verified) with real Claude Code and Codex turns on Linux.
- In **Connections**, [import local MCP servers](domain/permissions.md#local-mcp-storage) from JSON and review each command before saving.
- Add instructions to [connect CodeGraph in Connections](playbooks/workflows/connect-codegraph.md). By default CodeGraph leaves a background daemon running after Strix quits; the page shows how to turn it off and what that costs. Real provider turns have not been verified yet ([#24](https://github.com/startfirstbyte/strix-hub/issues/24)).
- **Connections** now has [MCP servers](domain/permissions.md#local-mcp-storage): add, edit, enable, test and remove local servers, and choose Allow, Ask or Block and read-only for each tool.
- Agents can now [list and call the tools of your MCP servers](domain/permissions.md#mcp-tool-calls) with `hub_mcp_tools` and `hub_mcp_call`, under the policy set for each tool.
- A read-only Codex turn in a project with its own MCP server no longer fails: Strix [switches that server off for the turn](domain/permissions.md).
- On Linux, changing screens or rooms [no longer animates](design/view-transition.md#linux), because the animation could hang the GPU and freeze the window.

## 2026-12-27

- A task that asks the user now [shows the whole question above the message box](design/decisions.md#rooms-roles-and-permissions), with the offered choices and a field for another answer.
- Strix now [keeps work in progress](design/decisions.md#phòng-vai-quyền): unsent files per room, the New room setup, the last room, the sidebar and each room's side panels.

## 2026-12-26

- The sidebar now [keeps projects and rooms in a fixed order](design/decisions.md#phòng-vai-quyền). Opening or messaging a room no longer moves them.

## 2026-12-25

- Room info is now [a panel between the chat and Canvas](design/decisions.md#git-branches-and-pull-requests), and both panels can be open together.

## 2026-12-24

- A message queued for an agent that is out of quota now shows when the quota resets.
- A waiting task now [shows what holds it](domain/work-planning.md#what-a-waiting-task-shows): the blocking task, who must answer, the approval card, or when the Hub tries again.
- A room can work in [its own Git worktree](domain/rooms-and-chat.md#room-worktrees): **New worktree** on New Room, an offer under a message that waits for another room, and removal with the room only when nothing can be lost. A test showed Antigravity edits files outside its folder without a card, so its turns in a worktree room are denied the project folder.

## 2026-12-23

- Add the draft [Waiting Reply Proposal](design/waiting-reply-proposal.md) for answering a user while their agent waits for the writer lock or runs a turn. Its first step is implemented: the read-only run, its limits, and its reply (schema 50).
- Add **Send now** to queued messages: a read-only run of Claude or Codex answers while the agent is busy or waits for the writer lock. A live test checks that neither can write. Antigravity gets it too, except in a project that starts programs of its own. A message is offered once, and a run is told which agents are running and what they wait for.
- Add the draft [Room Worktree Proposal](design/room-worktree-proposal.md) for rooms of one project that write at the same time. Only its first step is in the code: a room can store its own work folder, and the Hub reads and writes there (schema v49). No room can create a worktree yet.
- Removing a member now [moves its open tasks](domain/work-planning.md#failed-waiting-and-stopped-tasks) to another member (schema v47).
- The Hub now [moves the Master role](domain/rooms-and-chat.md#membership-and-the-master) when the Master reaches a usage limit (schema v48).
- Add the [Writing Specs](playbooks/workflows/writing-specs.md) playbook for changes to states, locks, task handoff, permissions, and recovery. The [agent guide](playbooks/agent-guidance.md#plan-a-change) now applies it when planning or starting a task.
- Change the [quality gates](playbooks/agent-guidance.md#quality-gates): agents run the tests that cover their change, and the full suite runs at the pre-push hook and in CI.
- Record that the sidebar [saves collapsed project groups and marks pinned and current rooms](design/decisions.md#phòng-vai-quyền), with room and pending permission totals on a collapsed group and an emphasized **New room**.
- Record that an agent can [ask to add a skill script](domain/permissions.md#skill-scripts) with `hub_skill_script_add`, and which [checks and risks](design/decisions.md#skills-library) apply.
- Record that stopping a turn also ends [background processes whose parent already exited](architecture/technical-spec.md#6-agents-launched-by-strix-agents), and that the desktop app stops its agents on a stop signal.
- Record the new [New room](design/decisions.md#phòng-vai-quyền) screen: setup below the task box, an agents menu, a confirmed Full access, and how a retry applies what is on screen before it sends anything.

## 2026-12-22

- Update the active documentation for the [core cleanup](https://github.com/startfirstbyte/strix-hub/issues/62). Auto and Full access are the only [room permission modes](domain/permissions.md#room-permission-mode), and the isolated Antigravity worker is gone. Record the new rules for [turn slots, wake-ups and retries](domain/agent-execution.md#turn-scheduling-timeouts-and-retries), [undelivered requests](domain/rooms-and-chat.md#message-routing-and-wake-ups), [failed and waiting tasks](domain/work-planning.md#failed-waiting-and-stopped-tasks), [project monitoring](domain/project-resources.md#git-and-pull-request-monitoring) and [schema v43 to v46](architecture/technical-spec.md#3-data).
- Record that a project can [always allow a skill script](domain/permissions.md#skill-scripts), so later runs of the same text have no card, and list the [rules and remaining risk](design/decisions.md#skills-library).
- Record how a skill revision [carries scripts](design/decisions.md#skills-library) and how [`hub_skill_run`](domain/permissions.md#skill-scripts) asks before every run and checks each script's SHA-256 (#46).

## 2026-12-21

- Record how a skill revision [carries reference documents](design/decisions.md#skills-library) and how agents read them (#45).

## 2026-12-20

- Record that an [artboard path in chat](design/decisions.md#design-canvas) opens Canvas on that artboard, and that **Run** opens it edge to edge in a dialog that covers the whole window.
- Record how Strix [stores tokens for each Claude model](architecture/technical-spec.md#3-data) and shows a room's usage by model in the Usage popover.
- Record that [Environment and changes](design/decisions.md#git-branches-and-pull-requests) no longer shows a **Context** figure.
- Point the [Git profile](playbooks/workflows/git-and-github-profile.md) and [issue and PR](playbooks/workflows/github-issues-and-pull-requests.md) playbooks at `startfirstbyte/strix-hub`, the current repository, instead of `startfirstbyte/strix`.
- Record that the [Canvas toolbar](design/decisions.md#design-canvas) is one compact row without the **All | One** switch and the open-folder button.

## 2026-12-19

- Add [Epic grouping and title rules](playbooks/workflows/github-issues-and-pull-requests.md#group-issues-into-epics) so an issue title shows which Epic it belongs to.
- Let Claude writers in Auto mode start subagents. Update the [Auto permission rules](domain/permissions.md), the [design decision](design/decisions.md), and the [subagent guidance](playbooks/agent-guidance.md) to allow one editing subagent at a time when the user authorizes it.
- Authorize a Claude Master to [hand execution to Sonnet or Haiku subagents](design/decisions.md#master-and-chat-replies) from its turn prompt.
- Record that the activity panel [names the model of Claude subagent work](design/decisions.md#master-and-chat-replies).

## 2026-12-16

- Enforce parts of the Rust playbook with Clippy and list the [lint coverage](playbooks/code/rust-clean-code.md#lint-coverage) of each rule.

- Rewrite the [TypeScript implementation rules](playbooks/code/typescript-clean-code.md#implementation-rules) as a numbered checklist with detail bullets, matching the [Rust implementation rules](playbooks/code/rust-clean-code.md#implementation-rules). Add rules for mirroring each Hub closed set once, keeping fast-changing state in the leaf component, showing loading, failure and empty states separately, and reviewable refactor commits. Add a [review workflow](playbooks/code/typescript-clean-code.md#review-workflow) and point `AGENTS.md`, `CLAUDE.md` and `GEMINI.md` at `#implementation-rules`.

- Add lessons from the Rust refactors to the [Rust implementation rules](playbooks/code/rust-clean-code.md#implementation-rules): HTTP error classes, no production `unwrap`/`expect`, `lock_or_recover`, waiter ordering, temporary credential files and link updates after a split. Note platform-gated code in [Rust verification](playbooks/code/rust-clean-code.md#verification). Point the [migration rule](playbooks/agent-guidance.md#change-the-repository-and-update-documentation) at `MIGRATIONS` and fix the room pin example links.

- Tell every provider in `AGENTS.md`, `CLAUDE.md` and `GEMINI.md` to check reviews against the [clean code playbooks](playbooks/code/index.md#shared-rules), and add a checklist step to the [Rust review workflow](playbooks/code/rust-clean-code.md#review-workflow).

## 2026-12-15

- Document [permission denial events](architecture/technical-spec.md#local-logs) and [how to trace a denial](domain/permissions.md#trace-a-denial) for [issue #208](https://github.com/startfirstbyte/strix/issues/208).

- List the [public Rust API](architecture/technical-spec.md#public-rust-api) by caller and map [file and provider modules](architecture/technical-spec.md#file-and-provider-modules) for [issue #198](https://github.com/startfirstbyte/strix/issues/198).

- Document the [poisoned mutex and panic policy](architecture/technical-spec.md#poisoned-mutex-and-panic-policy) and workspace `unwrap_used`/`expect_used` lints for [issue #199](https://github.com/startfirstbyte/strix/issues/199).

- Document typed [HTTP API errors](architecture/technical-spec.md#5-http-api-api), typed Tauri command errors in [`src-tauri/src/`](architecture/technical-spec.md#2-repository-map), and the unified [SQLite migration runner](architecture/technical-spec.md#3-data) for [issue #156](https://github.com/startfirstbyte/strix/issues/156).

- Document [CLI argument parsing and typed Hub responses](architecture/technical-spec.md#10-strix-cli) for [issue #156](https://github.com/startfirstbyte/strix/issues/156).

- Map the [task modules](architecture/technical-spec.md#task-modules) and [HTTP API modules](architecture/technical-spec.md#http-api-modules), and update [work planning](domain/work-planning.md#turn-completion-and-task-results) and API links for [issue #197](https://github.com/startfirstbyte/strix/issues/197).

- Map the [Hub modules](architecture/technical-spec.md#hub-modules) and update the message and turn references for [issue #196](https://github.com/startfirstbyte/strix/issues/196).

- Rewrite the [Rust implementation rules](playbooks/code/rust-clean-code.md#implementation-rules) as a scannable checklist with detail bullets. Add rules for splitting by responsibility, one dispatch point per closed set, one writer for stored state, reusing helpers and reviewable refactor commits. Add branch and issue-reference checks to the [Git profile](playbooks/workflows/git-and-github-profile.md#quick-verification-checklist) and [issue](playbooks/workflows/github-issues-and-pull-requests.md#create-an-issue) playbooks.

- Map the [permission modules](architecture/technical-spec.md#permission-modules) and update the [approval decision trace](domain/permissions.md#trace-an-allow-decision) for [issue #155](https://github.com/startfirstbyte/strix/issues/155).

- Document the [task status state machine](domain/work-planning.md#task-status-changes) and its debug log for [issue #175](https://github.com/startfirstbyte/strix/issues/175). Add rules for [single-writer state](playbooks/code/rust-clean-code.md#implementation-rules) and [observable behavior](playbooks/code/rust-clean-code.md#implementation-rules) to the Rust playbook.

- Document [agent turn lifecycle events and the provider silence warning](architecture/technical-spec.md#local-logs) for [issue #205](https://github.com/startfirstbyte/strix/issues/205).

- Document [diagnostic context](architecture/technical-spec.md#local-logs) and [failure reporting](design/decisions.md#host-resources) for issue #201.

- Document [local logs](architecture/technical-spec.md#local-logs) and [retention](design/decisions.md#host-resources) for [issue #201](https://github.com/startfirstbyte/strix/issues/201).

- Map the [agent modules](architecture/technical-spec.md#agent-modules) and update the [turn execution trace](domain/agent-execution.md#turn-results-and-source-paths) for [issue #155](https://github.com/startfirstbyte/strix/issues/155).

## 2026-12-13

- Document shared canvas kit injection (`strix:kit`, `_kit/`) in the [design canvas decisions](design/decisions.md#design-canvas), [project resources](domain/project-resources.md#canvas-artboards-and-comments), and [technical specification](architecture/technical-spec.md#8-attachments-and-canvas-roomsfilesrs). [Issue #64](https://github.com/startfirstbyte/strix/issues/64).
- Document the shared design kit rule, the Design kit section of the context pack, and the artboard kit lint in the [design canvas decisions](design/decisions.md#design-canvas). [Issue #64](https://github.com/startfirstbyte/strix/issues/64).

## 2026-12-11

- Improve navigation in the [knowledge index](index.md) and use task-focused headings and plain-text flows in the [domain references](domain/index.md), [architecture](architecture/index.md), and [playbooks](playbooks/index.md). Name the [skill management proposal](design/skill-management-proposal.md) by its subject and status.
- Add the [documentation writing rules](playbooks/workflows/writing-documentation.md) for file names, domain placement, and plain-text readability.
- Organize the [playbooks](playbooks/index.md) by code rules and task workflows. Archive the [issue job template](archive/issue-job-prompt.md) for the 2026-12-08 session.
- Add [TypeScript and React conventions](playbooks/code/typescript-clean-code.md) for frontend implementation, review, and verification.
- Add [GitHub issue and PR guidance](playbooks/workflows/github-issues-and-pull-requests.md) and English templates for scope, verification, and follow-ups.
- Add [shared clean code rules](playbooks/code/index.md#shared-rules) for Rust and TypeScript, including how to review comments and state changes.
- Standardize Rust messages, agent prompts, and tests in English, and document how to avoid redundant regression cases. [Product decisions](design/decisions.md#product) · [Rust clean code](playbooks/code/rust-clean-code.md#verification).
- Add [agent response guidance](playbooks/workflows/agent-responses.md) to repository startup instructions and Strix room prompts.
- Document how the desktop app cancels pending sign-in attempts and how the Hub reads room summaries in one SQLite statement. [Sign-in decisions](design/decisions.md#cli-sign-in) · [Data](architecture/technical-spec.md#3-data).
- Add the [Rust clean code playbook](playbooks/code/rust-clean-code.md) to the shared agent guidance.
- Translate the documentation and repository guidance into English. Align domain terminology with the UI, API, and source.
- Use identical [agent startup files](../AGENTS.md) and keep shared and CLI-specific rules in the [agent guide](playbooks/agent-guidance.md).
- Group documentation by [architecture](architecture/index.md), [domain](domain/index.md), [design](design/index.md), [playbook](playbooks/index.md), and [archive](archive/index.md).
- Add a [repository map](architecture/technical-spec.md#2-repository-map) covering domain code, shared layers, UI, configuration, and tests.
- Add a [domain map](domain/index.md) with terminology, rules, and source entry points.
- Consolidate document types. Use the [technical specification](architecture/technical-spec.md) for architecture, [decisions](design/decisions.md) for implementation status, and the [project README](../README.md) for startup.
- Replace the [feature snapshot](archive/feature-status.md) and [permission design](archive/permissions-design.md) with links to their full copies in Git history.
- Adopt OKF v0.2 under `docs/` and add the [index](index.md).
- Pin the [technical specification](architecture/technical-spec.md) citations to the source revision used for review.
