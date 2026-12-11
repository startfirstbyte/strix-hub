---
type: Playbook
title: Shared Strix agent guide
description: How all agents navigate source code, change the repository, write documentation, and run tests.
tags: [agents, development, documentation]
status: stable
---

# Shared Strix Agent Guide

## Navigate the Source

When the repository has `.codegraph/`, use `codegraph_explore` before searching or reading source code. Pass a file or symbol to get source and call paths. If the MCP tool is deferred, look it up by name. The shell alternative is `codegraph explore "<symbol or question>"`. If the repository has no index, use the usual source-navigation tools. The user decides whether to create an index.

Start with the [domain map](../domain/index.md) for behavior and the [repository map](../architecture/technical-spec.md#2-repository-map) for a known file.

## Respond to the User

Use the [agent response prompt](agent-responses.md#reusable-prompt). Lead with the verified outcome and surface the dependencies, configuration, and next decisions that affect it.

Follow the [GitHub issue and PR playbook](github-issues-and-pull-requests.md) when drafting or creating issues and pull requests. Write their bodies in English.

## Clean Code

Apply these rules when implementing or reviewing Rust and TypeScript. Follow the [Rust clean code playbook](rust-clean-code.md) for Rust-specific rules.

- **Name the operation and its data.** Use domain terms from the UI, API, or surrounding module. A caller should be able to tell what a function does and which state it can change. Use types and named values to make valid states and important conditions visible.
- **Keep the main flow easy to follow.** Give each function one coherent responsibility. Handle early exits with guard clauses where they make the main path clearer. Keep state changes and side effects visible. Extract a helper when its name describes a distinct operation or it gives a shared rule one home.
- **Keep rules where they belong.** Reuse the existing operation at its normal entry point. Keep domain decisions in the module that owns them, and keep transport and UI code focused on their own responsibilities. During a refactor, preserve results, errors, and side effects that callers rely on.
- **Use comments for context the code cannot express clearly.** Explain a surprising choice, an invariant the code cannot enforce, a lock order, a compatibility constraint, or a safety requirement. When a comment narrates a branch or assignment, first try a clearer name or simpler flow. Preserve public API documentation and meaningful constraints.

In review, read the changed function with its comments hidden. Check that its purpose, main path, and effects are clear. Then read the comments and check that they add context a future maintainer needs. For example, `toggleProvider` names the `replacementMaster` it selects from enabled providers when the current Master is disabled. The name and branch make the state change visible. [Lobby](../../src/components/workspace/Lobby.tsx).

## Change the Repository and Update Documentation

- Write repository documentation, source comments, application messages, agent prompts, and test descriptions in English. Match terms to existing UI labels, API names, and code symbols. Use multilingual test data when it exercises language handling or compatibility with stored data. Agents should answer users in the user's language.
- For a persistent schema change, update `db/schema.sql`, add a numbered migration under `db/migrations/`, and extend `prepare` and `SCHEMA_VERSION` in `crates/hub/src/storage/db.rs`. Verify fresh databases and upgrades from existing versions.
- When behavior changes, update the [design decisions](../design/decisions.md). When module boundaries or runtime flows change, update the [technical specification](../architecture/technical-spec.md). Follow the [OKF maintenance guidance](../index.md#maintaining-the-documentation) when editing the bundle.
- Keep `AGENTS.md`, `CLAUDE.md`, and `GEMINI.md` identical and under 40 lines each, including blank lines and comments. Update all three together when startup instructions change. Keep shared policy and CLI-specific details on this page.

## CLI-Specific Guidance

- **Codex.** See the [Codex adapter](../../crates/hub/src/agents/providers/codex.rs) for CLI arguments, session resume, and output parsing.
- **Claude Code.** See the [Claude adapter](../../crates/hub/src/agents/providers/claude.rs) for turns and sessions, and the [sign-in flow](../../crates/hub/src/agents/login.rs) for login. Preserve the `TempMcpConfig` lifetime in the [adapter reference](../architecture/technical-spec.md#6-agents-launched-by-strix-agents) and the lock order in [Permissions and Approval](../domain/permissions.md).
- **Antigravity.** See the [Antigravity adapter](../../crates/hub/src/agents/providers/antigravity.rs) for `agy` arguments, session resume, and output parsing. Preserve the tests for legacy JSON and streaming results when editing the parser.

<a name="kiểm-thử"></a>
## Testing

Run checks from the repository root. See the [README](../../README.md#desktop-app) for desktop setup and startup.

```sh
cargo test
cargo test -p strix-hub --test e2e
cargo test -p strix-hub --lib migrates_v18_without_resetting_session_size
npm run build
```

`npm run build` type-checks TypeScript and builds the frontend. `crates/hub/tests/agents.rs` runs on Unix because it uses shell scripts to stand in for `claude` and `agy`.
