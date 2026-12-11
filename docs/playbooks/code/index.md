---
type: Playbook
title: Shared clean code
description: Common implementation and review rules for the Strix Rust and TypeScript codebases.
tags: [development, review]
status: stable
---

# Shared Clean Code

Apply the shared rules alongside the playbook for the files you are implementing or reviewing.

| Code path | Playbook |
| --- | --- |
| `crates/hub/`, `src-tauri/` | [Rust Clean Code](rust-clean-code.md) |
| `src/` | [TypeScript Clean Code](typescript-clean-code.md) |

## Shared Rules

- **Name the operation and its data.** Use domain terms from the UI, API, or surrounding module. A caller should be able to tell what a function does and which state it can change. Use types and named values to make valid states and important conditions visible.
- **Keep the main flow easy to follow.** Give each function one coherent responsibility. Handle early exits with guard clauses where they make the main path clearer. Keep state changes and side effects visible. Extract a helper when its name describes a distinct operation or it gives a shared rule one home.
- **Keep rules where they belong.** Reuse the existing operation at its normal entry point. Keep domain decisions in the module that owns them, and keep transport and UI code focused on their own responsibilities. During a refactor, preserve results, errors, and side effects that callers rely on.
- **Use comments for context the code cannot express clearly.** Explain a surprising choice, an invariant the code cannot enforce, a lock order, a compatibility constraint, or a safety requirement. When a comment narrates a branch or assignment, first try a clearer name or simpler flow. Preserve public API documentation and meaningful constraints.

## Review

Read the changed function with its comments hidden. Check that its purpose, main path, and effects are clear. Then read the comments and check that they add context a future maintainer needs. For example, `toggleProvider` names the `replacementMaster` it selects from enabled providers when the current Master is disabled. The name and branch make the state change visible. [Lobby](../../../src/components/workspace/Lobby.tsx).
