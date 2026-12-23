---
type: Playbook
title: Shared Strix agent guide
description: How all agents navigate source code, change the repository, write documentation, and run tests.
tags: [agents, development, documentation]
status: stable
---

# Shared Strix Agent Guide

Use the [playbooks index](index.md) to find the rules and workflows that apply to the task.

## Navigate the Source

When the repository has `.codegraph/`, use `codegraph_explore` before searching or reading source code. Pass a file or symbol to get source and call paths. If the MCP tool is deferred, look it up by name. The shell alternative is `codegraph explore "<symbol or question>"`. If the repository has no index, use the usual source-navigation tools. The user decides whether to create an index.

Start with the [domain map](../domain/index.md) for behavior and the [repository map](../architecture/technical-spec.md#2-repository-map) for a known file.

## Respond to the User

Use the [agent response prompt](workflows/agent-responses.md#reusable-prompt). Lead with the verified outcome and surface the dependencies, configuration, and next decisions that affect it.

Follow [Switch to the `startfirstbyte` Git and GitHub Profile](workflows/git-and-github-profile.md) before running Git pushes or GitHub CLI (`gh`) commands in this repository.

Follow the [GitHub issue and PR playbook](workflows/github-issues-and-pull-requests.md) when drafting or creating issues and pull requests. Write their bodies in English.

## Plan a Change

Before you plan or start a new task, check [When to Write a Spec](workflows/writing-specs.md#when-to-write-a-spec). If the change needs one, write and get approval for the spec first. Otherwise, plan and work as usual.

## Assign and Review Work in Labels Rooms

When assigning work with `hub_tasks`, put the relevant wording from the user's original request in the task brief. Quote it verbatim in the user's language. Describe the assignment and any decisions separately. Set the task label and dependencies in `hub_tasks`.

Write every plan step or task brief, for `hub_tasks` or a subagent, in enough detail that a small model such as Haiku can finish it without asking. Name the exact files, symbols, or commands. State the expected change, the constraints, and the decisions already made. List ordered steps for non-trivial work and say how to verify the result. The Master's turn prompt applies the same rule. [Turn prompt](../../crates/hub/src/agents/prompts.rs).

Use this brief template.

```text
Original request
> <Verbatim excerpt from the user's request>

Scope and decisions
<Work assigned to this task, constraints, and decisions already made>

Acceptance checks
<Expected result and how to verify it>
```

Check the room history and linked work before asking for clarification. Ask once with all unresolved questions that affect the work. Continue independent work while waiting. If an answer is optional, state the assumption you use. Wait for any required decision or approval.

Review a specific PR or commit. Include the PR link or commit SHA in the brief and in the findings. In an active labels-room turn, use [`hub_review_diff`](../../crates/hub/src/transport/mcp/review_diff.rs) with `target.kind = "pull_request"` and the PR `number`, or `target.kind = "commit"` and the commit `sha`. Report any part of the diff you could not verify.

When delegation is authorized, scope subagents to read-only work. Give each subagent the paths or review target it should inspect and have it return findings with evidence. The assigned writer makes repository changes and verifies the result. The assigned writer may let one subagent at a time edit the working tree when the user authorizes it. In a `labels` room, the turn prompt gives a Claude Master this authorization. The brief names the files and checks. The writer reviews the diff and verifies the result before reporting it. [Subagent guidance in the turn prompt](../../crates/hub/src/agents/providers/mod.rs).

## Clean Code

When implementing or reviewing code, apply the [shared clean code rules](code/index.md#shared-rules) together with the language playbook for each area you touch.

- For Rust in `crates/hub/` and `src-tauri/`, follow [Rust Clean Code](code/rust-clean-code.md).
- For TypeScript and React in `src/`, follow [TypeScript Clean Code](code/typescript-clean-code.md).

## Change the Repository and Update Documentation

Follow [Writing Documentation](workflows/writing-documentation.md) when creating, editing, or moving repository documentation.

- Write repository documentation, source comments, application messages, agent prompts, and test descriptions in English. Match terms to existing UI labels, API names, and code symbols. Use multilingual test data when it exercises language handling or compatibility with stored data. Agents should answer users in the user's language.
- For a persistent schema change, update `db/schema.sql`, add a numbered migration under `db/migrations/`, append a `Migration` entry to `MIGRATIONS` and raise `SCHEMA_VERSION` in `crates/hub/src/storage/db.rs`. Verify fresh databases and upgrades from existing versions.
- When behavior changes, update the [design decisions](../design/decisions.md). When module boundaries or runtime flows change, update the [technical specification](../architecture/technical-spec.md). Follow the [OKF maintenance guidance](../index.md#maintaining-the-documentation) when editing the bundle.
- Keep `AGENTS.md`, `CLAUDE.md`, and `GEMINI.md` identical and under 40 lines each, including blank lines and comments. Update all three together when startup instructions change. Put repository-wide guidance here and link to the playbook for each topic.

## CLI-Specific Guidance

- **Codex.** See the [Codex adapter](../../crates/hub/src/agents/providers/codex.rs) for CLI arguments, session resume, and output parsing.
- **Claude Code.** See the [Claude adapter](../../crates/hub/src/agents/providers/claude.rs) for turns and sessions, and the [sign-in flow](../../crates/hub/src/agents/login.rs) for login. Preserve the `TempMcpConfig` lifetime in the [adapter reference](../architecture/technical-spec.md#6-agents-launched-by-strix-agents) and the lock order in [Permissions and Approval](../domain/permissions.md).
- **Antigravity.** See the [Antigravity adapter](../../crates/hub/src/agents/providers/antigravity.rs) for `agy` arguments, session resume, and output parsing. Preserve the tests for legacy JSON and streaming results when editing the parser.

## Quality Gates

These gates apply to every provider, because they run as repository scripts and Git hooks rather than provider settings.

- While developing, run only the tests that cover the code you are changing. Do not run the full suite after each change.
- Before you report work as done, run `./scripts/check.sh --changed --no-test` (on Windows use the Git Bash that ships with Git) and the tests that cover your change. The script runs [`rules-check`](../../scripts/rules-check.mjs), formatting, lint and type checks for the areas you touched. Name the tests you ran and say that the full suite has not run yet.
- The full suite for the changed areas runs at the pre-push hook, and CI runs it on the pull request. Run it yourself with `./scripts/check.sh --changed` before you report only when the user asks, or when you cannot tell which tests cover the change. A schema migration or a widely shared helper is a typical case.
- `npm install` enables the hooks in `.githooks/` through the `prepare` script. The pre-commit hook checks staged lines, `rustfmt` and ESLint. The pre-push hook runs `check.sh --changed`. The post-merge hook syncs an existing CodeGraph index after `main` is pulled. Never bypass them with `--no-verify`.
- `rules-check` checks only added lines against the playbook rules that Clippy and ESLint do not enforce. Each finding names its rule. Fix errors. Fix warnings unless the rule does not fit the code, then add `// rules-check: allow <rule-id> <reason>` on or above the line.

<a name="kiểm-thử"></a>
## Testing

Run checks from the repository root. Choose them by the files and behavior affected, as [Quality Gates](#quality-gates) describes. The blocks below list the available commands. See the [README](../../README.md#desktop-app) for desktop setup and startup.

### Rust

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test
cargo test -p strix-hub --test e2e
cargo test -p strix-hub --lib migrates_v18_without_resetting_session_size
```

The `crates/hub/tests/agents.rs` suite runs on Unix because it uses shell scripts to stand in for `claude` and `agy`. See [Rust verification](code/rust-clean-code.md#verification) for targeted checks.

### Frontend

```sh
npm run build
npm test
npm run lint
```

`npm run build` type-checks TypeScript and builds the frontend. `npm test` runs the frontend unit tests. `npm run lint` runs ESLint. See [TypeScript verification](code/typescript-clean-code.md#verification) for affected desktop scenarios.

### Documentation

Follow the [documentation review steps](workflows/writing-documentation.md#verify-before-publishing). Read the raw Markdown and check the paths and anchors from the relevant index.
