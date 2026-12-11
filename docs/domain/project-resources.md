---
type: Reference
title: Project Resources
description: Attachments, artboards, and Git and PR state associated with a room.
tags: [ddd, projects, files, canvas, git]
status: stable
generated: { by: codex/gpt-6, at: "2026-12-11T13:54:16Z" }
sources:
  - id: room-files
    resource: https://github.com/startfirstbyte/strix/blob/7d19a70e30e86b4b1dfd0cf73e10d451fbf92dc0/crates/hub/src/rooms/files.rs
    title: Room attachments and canvas
  - id: project-watch
    resource: https://github.com/startfirstbyte/strix/blob/7d19a70e30e86b4b1dfd0cf73e10d451fbf92dc0/crates/hub/src/projects/watch.rs
    title: Git, pull request, and canvas monitoring
---

# Project Resources

| Term | Meaning |
|---|---|
| Project | The directory a room uses for files, canvas, and Git state. |
| Attachment (`Attachment`) | A record associating a file with a room. A message can reference it. |
| Artboard | An HTML file in a canvas page, normally in `.strix/canvas/<page>/`. The Hub also reads `canvas/` for older projects. |
| PR State | GitHub data the Hub fetches through `gh`, such as CI, review, or merge status. |

**Rules.** Picking a file, dropping a file, or pasting an image in chat uses the upload flow and creates a copy in `.strix/files/`. MCP `hub_attach` records a `FILE` message with a relative path and stores the name, type, size, and SHA-256. An agent file already in the project stays in place. An external file is copied into `.strix/files/`. The Hub ignores `files/` through `.strix/.gitignore`.[^room-files] The user flow for selecting a project file and attaching it by reference is pending at the source revision used here. [Issue #65](https://github.com/startfirstbyte/strix/issues/65)

**Project monitoring.** `watch_loop` checks rooms active in the past hour every 10 seconds. The Hub reads branches with Git and PRs with `gh`. Override the executables with `STRIX_GIT` and `STRIX_GH`. The Hub discovers PRs from the room branch, a chat message, or explicit linking, then checks them every two minutes or after a related change. PR changes create room events. Canvas changes advance a version so the UI refreshes.[^project-watch] A canvas comment posts a chat message addressed to `@Designer` by default and includes the artboard path and coordinates.[^room-files]

**Code path.** `POST /api/rooms/{code}/files` calls `upload_user_file` in [rooms/files.rs](../../crates/hub/src/rooms/files.rs). [Rooms and Chat](rooms-and-chat.md) associates attachment IDs with the message on send. For an incorrect PR status, start with `check_room` and `watch_loop` in [projects/watch.rs](../../crates/hub/src/projects/watch.rs).

[^room-files]: [rooms/files.rs](../../crates/hub/src/rooms/files.rs) manages room attachments and canvas.
[^project-watch]: [projects/watch.rs](../../crates/hub/src/projects/watch.rs) tracks branch, PR, and canvas state per room.
