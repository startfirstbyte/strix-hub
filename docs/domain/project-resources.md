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

The project is the directory a room uses for attachments, canvas artboards, and Git state. The Hub associates files with rooms and reports project changes to the UI and agents.

## Attachments and File Storage

An `Attachment` associates a file with a room. A message can reference it.

- Picking or dropping a file or pasting an image in chat creates a copy in `.strix/files/`. `POST /api/rooms/{code}/files` calls `upload_user_file`. On send, the room associates the attachment IDs with the message. [Upload code](../../crates/hub/src/rooms/files.rs) · [Rooms and Chat](rooms-and-chat.md).
- MCP `hub_attach` records a `FILE` message with a relative path and stores the name, type, size, and SHA-256. An agent file already in the project stays in place. The Hub copies an external file into `.strix/files/` and adds `files/` to `.strix/.gitignore`.[^room-files]

Attaching a project file by reference from the UI is pending at the source revision cited here. [Issue #65](https://github.com/startfirstbyte/strix/issues/65).

## Canvas Artboards and Comments

An artboard is an HTML file in a canvas page, normally in `.strix/canvas/<page>/`. The Hub also reads `canvas/` for older projects. An artboard can declare `<meta name="strix:kit" content="kit.css">` to receive the shared stylesheet from `_kit/` in the canvas folder when the Hub serves it.[^room-files] It can also declare `<meta name="strix:group" content="Header">` to join a topic group on the canvas and its artboard list.[^room-files] Design members get the kit rule in their instructions and the kit class list in their context pack. In projects with `_kit/`, the Hub posts one event for each changed artboard that breaks the kit rules.[^project-watch] Canvas changes, including edits to `_kit/*.css`, advance a version so the UI refreshes.[^project-watch] A canvas comment posts a chat message addressed to `@Designer` by default, with the artboard path and coordinates.[^room-files]

## Git and Pull Request Monitoring

`watch_loop` checks rooms active in the past hour every 10 seconds. The Hub reads branches with Git and GitHub pull request state with `gh`, including CI, review, and merge status. Override the executables with `STRIX_GIT` and `STRIX_GH`.[^project-watch]

Canvas and Git checks run for up to four rooms at a time. Pull request checks run in the background, also up to four at a time, so a slow or failing `gh` call does not delay canvas or Git updates in any room. A room has at most one background pull request check in progress. A manual refresh runs its own check. A branch change or a new link during that check queues one more after it.[^project-watch]

The Hub discovers a PR from the room branch, a chat message, or an explicit link. It checks the PR every two minutes or after a related change. PR changes create room events. For incorrect PR status, start with `watch_loop` and `check_prs`. **Refresh** runs the same checks through `check_room`. [Project watcher](../../crates/hub/src/projects/watch.rs).

[^room-files]: [rooms/files.rs](../../crates/hub/src/rooms/files.rs) manages room attachments and canvas.
[^project-watch]: [projects/watch.rs](../../crates/hub/src/projects/watch.rs) tracks branch, PR, and canvas state per room.
