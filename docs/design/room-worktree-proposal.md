---
type: Design
title: Room Worktree Proposal
description: Let New Room create a Git worktree, so two rooms of one project can write at the same time.
tags: [rooms, scheduler, git, worktree]
status: draft
---

# Room Worktree Proposal

New Room can create a Git worktree for the room. Agents in that room work there, so they do not wait for a writing turn in the project folder. The room stays in the same project.

Facts come from `feat/master-handoff` at `1dfa96e6`. "Yes" under Verified means it was run in a scratch repository or read at the cited line. Current Rules were read before any Hub code changed.

All steps of the [implementation order](#implementation-order) are implemented, so Current Rules describe the code before them. Shipped behavior is in [Room Worktrees](../domain/rooms-and-chat.md#room-worktrees).

## Request

> while working on project, but open new room it stuck because of agent is working in another sesssion. Why! Can we open a worktree ?

> Plan that feature

> Cái gì dấu hiệu nào sẽ thông báo cho agent biết là nên tạo 1 worktree làm việc ?

> Thêm vào spec

## Goals and Non-Goals

| Goal | Non-goal |
| --- | --- |
| Rooms of one project write at the same time. | One worktree per turn or per member. |
| A worktree room uses the project's permission rules and skills. | Merging, rebasing, or opening a pull request. |
| The user chooses a worktree per room. | Moving an existing room into a worktree. |
| Strix never deletes user work. | Copying uncommitted changes, `.env`, or installed dependencies. |
| The user learns when a worktree would have avoided a wait. | An agent deciding on, or creating, a worktree. |
| | A worktree option in the CLI. |

## Current Rules

| ID | Rule | Source | Verified |
| --- | --- | --- | --- |
| C1 | One write turn runs per room and per Git working tree. | `writer_lock_held` in [scheduler.rs](../../crates/hub/src/agents/scheduler.rs) | Unverified. `rooms_on_one_working_tree_take_turns_writing` covers it. |
| C2 | A turn woken by the user or by a permission grant, with no task, is a write turn. | `label_turn_access`, same file | Yes |
| C3 | A new room with another folder string is another project. | `upsert_project` in [rooms.rs](../../crates/hub/src/hub/rooms.rs) | Yes |
| C4 | A member added to a room later gets the project folder. | `launch_labels_agent` in [jobs.rs](../../crates/hub/src/agents/jobs.rs) | Yes |
| C5 | Providers, skill scripts, and reviewed commands run in `members.folder`. | `agent_job_from_db`, same file | Yes |
| C6 | Uploads, attachments, canvas, the file browser, and skill documents use the project folder. | `project_folder` in [files.rs](../../crates/hub/src/rooms/files.rs) | Yes |
| C7 | `hub_review_diff` reads the project folder. | [review_diff.rs](../../crates/hub/src/transport/mcp/review_diff.rs) | Yes |
| C8 | The branch, PR, and canvas watch, a manual refresh, and the environment panel read the project folder. A member folder that differs gets only its branch read. | `active_rooms`, `refresh_room`, `member_folders` in [watch.rs](../../crates/hub/src/projects/watch.rs) | Yes |
| C9 | Moving a project moves every Strix member whose folder equals the old project folder. | `move_project_agents` in [session.rs](../../crates/hub/src/agents/session.rs) | Yes |
| C10 | Deleting a room removes its unreferenced user uploads, when its turns have exited. Other files stay. | `cleanup_purged_room` in [rooms.rs](../../crates/hub/src/hub/rooms.rs) | Yes |
| C11 | `git worktree remove` refuses changed and untracked files that `git status` shows. It deletes ignored files and `assume-unchanged` edits, deletes untracked files when `status.showUntrackedFiles=no`, and drops commits held only by a detached `HEAD`. | Git 2.51.1 on Windows | Yes |
| C12 | A failing `post-checkout` hook makes `git worktree add` fail and leaves the worktree and branch. | Git 2.51.1 on Windows | Yes |
| C13 | The app gives up on a Hub call after 60 seconds. | [lib.rs](../../src-tauri/src/lib.rs) | Yes |
| C14 | The Hub's Git runner keeps an inherited `GIT_DIR`. | `run` in [git.rs](../../crates/hub/src/projects/git.rs) | Yes |
| C15 | In an Auto room, a Claude turn gets no saved rule, and every permission request goes to the user. Antigravity gets saved command rules only. Codex gets none. | `uses_saved_rule` in [claude.rs](../../crates/hub/src/agents/providers/claude.rs), `begin_in_turn_permission` in [live.rs](../../crates/hub/src/permissions/live.rs), `load_turn_rules` in [mod.rs](../../crates/hub/src/agents/providers/mod.rs) | Yes |
| C16 | A Codex turn may write only under its member folder, and never to `.git`, so it asks before a commit in a project folder and in a worktree alike. | [codex.rs](../../crates/hub/src/agents/providers/codex.rs), `codex exec` 0.179.0 with `--sandbox workspace-write` on Windows | Yes |
| C17 | A turn that waits for the writer lock posts one room event, and each waiting user message shows "Another agent is editing". Neither says which room holds the lock. | `note_queued_turn` in [scheduler.rs](../../crates/hub/src/agents/scheduler.rs), [queueStatus.ts](../../src/components/workspace/chat/queueStatus.ts) | Yes |
| C18 | The user cannot cancel or move a waiting message. | No route or action does it; removing the member drops it, in [members.rs](../../crates/hub/src/hub/members.rs) | Yes |
| C19 | An Antigravity writer edits files outside its folder with no card, in the Auto and default profiles, and commits in a worktree. A `write_file(<path>)` deny rule refuses both its file tool and its shell under that path. | agy 1.6.3 on Windows, in scratch repositories | Yes |

C3 is why a worktree made by hand works today but loses the project's settings.

## Design

### Stored state

A migration after `048_master_handoff` adds three columns to `rooms`. All are `NULL` for a room without a worktree, including every existing room.

| Column | Holds |
| --- | --- |
| `folder` | The room's work folder. In a subfolder project, this is that subfolder inside the worktree. |
| `worktree` | The worktree root, which `git worktree remove` takes. |
| `worktree_start` | The commit the branch started from. |

The branch is always `strix/room-<code>`. Paths are stored plain, like `projects.folder`, never canonicalized to `\\?\`, because `rel_to_folder` compares strings. The subfolder comes from `git rev-parse --show-prefix`.

One helper, `Hub::room_folder`, returns `rooms.folder`, or `projects.folder` when it is `NULL`. SQL that joins many rooms uses `COALESCE(r.folder, p.folder)`.

`RoomInfo.folder` keeps meaning the project folder, because the navigator groups rooms and moves projects by it. Add `RoomInfo.work_folder`, which is `null` without a worktree, and `RoomInfo.work_folder_missing`. `folder_missing` keeps meaning the project folder, because the navigator offers to move the project when it is true.

Every Git command that creates, checks, or removes a worktree clears `GIT_DIR`, `GIT_WORK_TREE`, `GIT_INDEX_FILE`, and `GIT_COMMON_DIR`.

### Creation

`POST /rooms` takes `worktree: true`. The Hub runs it in its own task, so a dropped request cannot skip cleanup. It:

1. Validates the team.
2. Checks that the project folder is in a Git repository with a commit. Notes the project row, if the folder has one.
3. Reserves a room code whose path, worktree registration, and branch are all free. Records `HEAD` as the start commit.
4. Runs `git worktree add <parent>/<repo>.worktrees/<code> -b strix/room-<code> <start>`, outside the database lock. The limit is 45 seconds, under the app's 60. At the limit the Hub kills the process tree.
5. Writes the project, room, and members in one transaction. It fails if the project noted in step 2 is gone or has another folder.
6. On any failure from step 4 on, removes only what this call created: `git worktree remove -f -f`, then `git update-ref -d refs/heads/strix/room-<code> <start>`.

### Deletion

Deleting a room keeps its worktree and branch, unless all of these hold:

- The room has no chat message. `purge_room` reads this inside its transaction and carries it in `PurgedRoom`.
- Every turn has exited.
- `HEAD` is on `strix/room-<code>` at the start commit.
- `git -c status.showUntrackedFiles=all status --porcelain --ignored --untracked-files=all` is empty, after upload cleanup and after removing the `.strix/.gitignore` that the Hub wrote itself.
- `git ls-files -v` shows no `assume-unchanged` or `skip-worktree` entry.
- No other project folder or room folder is at or under the worktree.

Then the Hub runs `git -c status.showUntrackedFiles=all worktree remove`, followed by `git update-ref -d` with the start commit. A failed removal is logged and never fails the deletion. This also cleans up the room that the New Room screen discards when a failed attempt is retried with other settings.

The delete dialog shows the path that stays on disk.

### New Room screen

- A "New worktree" switch beside the folder, off by default. `GET /folders/worktree?path=` says whether to show it.
- Text under it: "Starts from the last commit. Uncommitted changes and ignored files are not copied."
- The retry key in [openRoom.ts](../../src/components/workspace/lobby/openRoom.ts) includes the switch, next to folder and team.
- The room header marks a worktree room, with the branch and folder in its tooltip. The environment panel shows both.
- [Room.tsx](../../src/components/workspace/Room.tsx) passes `work_folder ?? folder` to the canvas link opener.

### Suggesting a worktree

The agent gets no signal. A turn that waits for the writer lock has not started, so no agent is there to read one. An agent that runs `git worktree add` itself still works in its member folder, under the same lock. The Hub knows why a turn waits, so it tells the user, and the user decides.

- `writer_lock_holder` says who holds the lock: nobody, a turn in the same room, or a turn in another room. The Hub records the latest answer at each admission attempt, in memory. After a restart the next attempt records it again.
- A waiting user message that another room blocks shows "Another agent is editing in <room name>".
- Under it, **Open a room in a new worktree** opens New Room with the project folder filled in and the switch on. The button appears when the folder can have a worktree and the waiting room has none.
- The button creates nothing and sends nothing. The waiting message stays in its room and runs when the lock is free.
- New Room shows a hint when a write turn runs in the chosen folder's working tree: "An agent is editing this folder in <room name>. Turn on New worktree to work at the same time." `GET /folders/worktree` returns that room. The switch stays off.

A wait inside one room gets no suggestion, because a worktree room has one folder for all its agents.

### The project folder of a worktree room

The writer lock of a worktree room does not cover the project folder. Claude asks before editing it (C15), and Codex cannot write it without asking (C16). An Antigravity turn gets one deny rule for each entry at the root of the project's working tree except `.git` (C19). Denying the whole root would also deny `.git`, where the worktree keeps its index and commits. Full access gets no rule (K34).

## Changes

| Rule | Becomes | Depends on the old rule |
| --- | --- | --- |
| C1 | Unchanged. A worktree is its own working tree. | |
| C4 | A new member gets the room folder. | |
| C6 | Uses the room folder. | Upload cleanup and `attachment_references` join `projects.folder` in SQL. Left unchanged, they check the wrong paths. |
| C6 | `local_path` and the design kit briefing use the room folder. | [briefing.rs](../../crates/hub/src/hub/briefing.rs) queries `projects.folder` in two places. |
| C7 | Reads the room folder. | Left unchanged, a reviewer in a worktree room reads another room's diff. |
| C8 | All of them read the room folder, so each room tracks its own branch and PR. | One manual refresh against the project folder would link the wrong PR to the room for good. |
| C9 | Skips members of rooms with a worktree, and posts the move notice only in rooms that move. | Without this, changing a project to a worktree path and back moves that room's members. |

C5 needs no change, because members already carry their own folder. C3 is avoided, because the room is created from the project folder.

## Writers

| State | Writer | Change |
| --- | --- | --- |
| `members.folder` | `insert_room_provider` in [labels.rs](../../crates/hub/src/hub/labels.rs) | Receives the room folder. |
| `members.folder` | `launch_labels_agent` | Reads the room folder. |
| `members.folder` | `move_project_agents` | Skips worktree rooms. |
| `rooms.folder`, `worktree`, `worktree_start` | `create_labels_room` | New, and the only writer. |

`add_test_member` and the verification fixtures insert members without a folder and need no change.

## Cases

| ID | Event | State before | Result | Test |
| --- | --- | --- | --- | --- |
| K1 | User sends a message | Another room writes in the project folder | The worktree room's turn starts, if a slot is free. | `worktree_room_writes_beside_the_project_room` |
| K2 | User sends a message | Three write turns run on the machine | Waits for a slot, as today. | `worktree_room_waits_for_a_free_slot` |
| K3 | Create | Folder is not in a Git repository | Rejected: "A worktree needs a Git repository". | `worktree_needs_git` |
| K4 | Create | Repository has no commit | Rejected: "Commit once before creating a worktree". | `worktree_needs_a_commit` |
| K5 | Create | Subfolder of the project is not committed | Rejected: "This folder is not in the last commit". | `worktree_needs_a_committed_subfolder` |
| K6 | Create | Project folder has uncommitted changes | Succeeds without them. | `worktree_starts_from_head` |
| K7 | Create | Path, registration, or branch is taken | The Hub picks another code before adding. | `worktree_skips_a_taken_name` |
| K8 | Create | `git worktree add` or its hook fails | Rejected with Git's message. Nothing this call made is left. | `failed_checkout_hook_leaves_nothing` |
| K9 | Create | Database write fails | Worktree and branch are removed. | `failed_insert_removes_the_worktree` |
| K10 | Hub stops | During creation | An orphan worktree may stay. The Hub does not remove it. | Accepted limit |
| K11 | Member added | Worktree room | Gets the room folder. | `added_member_uses_the_room_folder` |
| K12 | Member removed, or Master handoff | Worktree room | Tasks move within the room, so the folder is the same. | `handoff_stays_in_the_worktree` |
| K13 | Room deleted | All deletion conditions hold | Worktree and branch are removed. | `deleting_an_untouched_room_removes_its_worktree` |
| K14 | Room deleted | Messages, or any changed, untracked, or ignored file | Worktree and branch stay. | `deleting_a_used_room_keeps_its_worktree` |
| K15 | Room deleted | During a turn | Turn stops. A room with a turn has a message, so the worktree stays. | Same as K14 |
| K16 | Project deleted | Has worktree rooms | Each room follows K13 or K14. | `deleting_a_project_keeps_used_worktrees` |
| K17 | Turn starts | Worktree removed by hand | Fails: "Project folder ... does not exist". The room shows its worktree as missing. The project is not marked missing. | `missing_worktree_does_not_mark_the_project_missing` |
| K18 | Project moved | Worktree outside the project | Room folder is unchanged, and the room gets no move notice. The dialog says to run `git worktree repair`. | `moving_a_project_never_moves_worktree_room_members` |
| K19 | Another room opens the worktree path | Worktree room writes | Waits, because of C1. | `worktree_room_writes_beside_the_project_room` |
| K20 | Watch or manual refresh | Worktree room on its own branch | The room shows that branch and links its PR, not the project folder's. | `refreshing_a_worktree_room_reads_its_worktree` |
| K21 | Room deleted | No message, but new commits, a detached `HEAD`, or a rebase in progress | Worktree stays. | `deleting_a_room_keeps_a_worktree_with_commits` |
| K22 | Room deleted | Untracked files hidden by config, or `assume-unchanged` edits | Worktree stays. | `deleting_keeps_hidden_changes` |
| K23 | Room deleted | Another project or room uses a folder inside the worktree | Worktree stays. | `deleting_a_room_keeps_a_worktree_another_project_uses` |
| K24 | Room discarded on retry | Had an upload, so the Hub wrote `.strix/.gitignore` | Worktree and branch are removed. | `discarding_a_room_with_uploads_removes_its_worktree` |
| K25 | Room deleted | A process still uses the folder | Deletion succeeds. The folder stays and the failure is logged. | `failed_removal_does_not_fail_the_delete` |
| K26 | Create | `git worktree add` passes 45 seconds | Rejected. Nothing this call made is left. | `timed_out_worktree_add_leaves_nothing` |
| K27 | Create | The app drops the request | Creation or cleanup still finishes. | `creation_survives_a_dropped_request` |
| K28 | Create | Project moved or deleted meanwhile | Rejected and cleaned up. | `project_change_during_creation_rejects_the_room` |
| K29 | Project folder changed to a worktree path, then back | Worktree room | Its members keep the worktree. | `moving_a_project_never_moves_worktree_room_members` |
| K30 | Parent folder renamed, moving the repository and `.worktrees` | Worktree rooms | They show a missing worktree. No repair in the first version. | Accepted limit |
| K31 | A worktree agent edits a project folder file | Auto room | Claude asks the user (C15). Antigravity is refused (C19). | `a_worktree_turn_cannot_edit_the_project_folder` for Antigravity |
| K32 | User opens a canvas link with a path in the worktree | Worktree room | The artboard opens. | "an artboard path inside the worktree is a canvas link" |
| K33 | A writing agent edits a file in its worktree | Worktree room | Allowed without a prompt, as in a project folder today. | `worktree_starts_from_head`: the member runs in the worktree |
| K34 | A worktree agent edits a project folder file | Full access | Not asked, because Full access is the user's answer. The writer lock does not cover the edit. | Accepted limit |
| K35 | User sends a message | Another room writes in the same working tree | The message names that room and offers a worktree room. | `a_waiting_message_names_the_other_room` |
| K36 | User sends a message | An agent of the same room writes | No offer. | `a_wait_inside_one_room_offers_no_worktree` |
| K37 | Message waits | Folder is not in Git, or has no commit | The room is named. No button. | "a folder that cannot have a worktree gets no offer" |
| K38 | Message waits | The waiting room already has a worktree | The room is named. No button. | "a worktree room gets no offer and does not ask about its folder" |
| K39 | Message waits | For a free slot, a quota reset, or a retry | No offer. | `only_a_writer_lock_wait_offers_a_worktree` |
| K40 | Lock holder changes | From another room to the same room | The offer goes away. | `the_offer_follows_the_lock_holder` |
| K41 | User opens the offer | Message is waiting | New Room opens with the switch on. The message stays queued where it is. | "offers a worktree only for a wait on another room, and sends nothing" |
| K42 | User picks a folder in New Room | A write turn runs there | A hint names the room. The switch stays off. | "a folder another room is editing gets a hint, and the switch stays off" |
| K44 | An Antigravity worktree agent creates a file directly in the project root | Auto room | Allowed, because no rule names a file that does not exist yet. | Accepted limit |
| K43 | A task that another agent woke waits | Another room writes | No offer, because only user messages are listed. | Accepted limit |

Turn success, failure, stop, timeout, late finish, Resume, Restart, Retry, Mark done, Cancel, label changes, usage limits, permission answers, low memory, closing a room, and a Hub restart during a turn keep their current results. None of them reads or changes which folder a room uses.

## Invariants

| ID | Invariant | Test |
| --- | --- | --- |
| I1 | At most one write turn runs per Git working tree. | `rooms_on_one_working_tree_take_turns_writing`, plus K1 and K19 with a linked worktree |
| I2 | Every member of a worktree room has that room's folder. | K11, K29 |
| I3 | Every file the Hub reads or writes for a room resolves against the room folder. | The `hub::room_folder` tests and `reads_the_working_tree_of_a_worktree_room`: upload, relative `hub_attach`, canvas, file browser, review diff, design kit briefing, `local_path`, refresh, upload cleanup. K32 covers canvas links |
| I4 | A worktree room belongs to the project it was created from. | `worktree_room_belongs_to_the_project`, and K28. Rules and script trust are keyed on the project |
| I5 | The Hub removes a worktree only when no message, commit, file, or hidden change can be lost, and no other project or room uses it. | K14, K21, K22, K23 |
| I6 | A rejected or timed-out creation leaves no room, and nothing that call created. | K8, K9, K26, K27 |
| I7 | A room without a worktree behaves as before. | Existing tests |
| I8 | The Hub offers a worktree only for a user message that another room's write turn blocks. | K35, K36, K39, K40 |
| I9 | Showing or opening the offer creates no worktree and sends no message. | K41, K42 |

## Risks

- A new worktree has no ignored or untracked files. Agents may need to install dependencies, and the first build is slower and uses more disk.
- A large repository may not check out within 45 seconds, so it cannot get a worktree.
- An Antigravity worktree turn can still create a new file, or a new folder, directly in the project root (K44).
- All worktrees share one stash. `git stash pop` in one room can apply another room's changes.
- Git exports `GIT_DIR` to hooks in a linked worktree. Tests run by a hook can then write to the main repository. This repository's `pre-push` hook unsets it. Other projects' hooks may not.
- `git worktree add` runs the repository's `post-checkout` hook and does not initialize submodules.

## Implementation Order

1. Done. Migration, `room_folder`, and every reader in C4 and C6 to C9, with no way to create a worktree yet. Nothing changes for users.
2. Done. Worktree creation, its failure cleanup, and the Antigravity deny rules.
3. Done. Deletion rules.
4. Done. New Room switch, header, canvas links, and delete dialog. The environment panel already showed the work folder and branch.
5. Done. The worktree suggestion.
6. Done. Shipped rules are in [Rooms and Chat](../domain/rooms-and-chat.md), and the decision is in [Design Decisions](decisions.md).

## Open Questions

The requester answered Q1 to Q8 on 2026-12-23 and Q9 on 2026-12-24. Q7 came from the review, and Q9 from the tests before step 2.

| Question | Recommendation | Decides | Answer |
| --- | --- | --- | --- |
| Q1. Which commit does the branch start from? | The project folder's `HEAD`, which is what the user is working on. The other choice is the default branch. | Requester | Accepted |
| Q2. Where do worktrees live? | `<parent>/<repo>.worktrees/<code>`. Inside the project, file search and build tools would pick them up. Inside the Hub data folder, skill scripts refuse to run. | Requester | Accepted |
| Q3. Is the switch on by default? | Off. A worktree costs disk and setup, and leaves a branch to merge. | Requester | Accepted |
| Q4. Does deleting a room remove a used worktree? | No. C11 shows removal can destroy work. | Requester | Accepted |
| Q5. Does Strix copy `.env` or install dependencies? | No in the first version. | Requester | Accepted |
| Q6. What if Codex cannot commit in a worktree (C16)? | Test it before step 2. Keep the sandbox as it is and let Codex ask for permission, because write access to the main `.git` also covers its hooks. | Requester | Accepted |
| Q7. Must a worktree agent ask before editing files in the project folder, where it holds no writer lock? | Yes. | Requester | Yes. Auto rooms already ask a Claude agent (C15), so this needs no new rule code. |
| Q8. Does the offer move the waiting message to the new room? | Not in the first version. C18 means it needs a way to cancel a queued message first. Until then the message still runs in its room, so sending it again in the new room would do the work twice. | Requester | No. A message belongs to the work of its room. While it waits, the user wants an answer, or to be told to wait. |
| Q9. An Antigravity worktree agent can still create a new file in the project root (K44). Is that accepted? | Yes. Blocking it would also block commits in the worktree. | Requester | Accepted on 2026-12-24 |

## Review

A fresh agent that had not seen the author's reasoning attacked the first draft on 2026-12-23. It found ways to lose work on deletion (K21 to K23), creation failures that leave debris (K8, K26 to K28), and missed readers (K20, K32). The author reproduced the Git behavior in C11 and C12 and read the cited code for most other findings. The order in K28 is inferred. The reviewer also reported that a saved file rule lets a worktree agent edit the project folder; C15 shows that Auto rooms do not apply such rules. The reviewer did not trace every path that starts a turn, so K15 rests on a partial check.
