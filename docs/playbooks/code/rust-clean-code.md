---
type: Playbook
title: Rust clean code
description: Implementation and review rules for Rust changes in the Strix workspace.
tags: [rust, development, review]
status: stable
sources:
  - id: rust-style
    resource: https://doc.rust-lang.org/style-guide/
    title: Rust Style Guide
  - id: rustfmt
    resource: https://github.com/rust-lang/rustfmt#verifying-code-is-formatted
    title: Verifying formatting with rustfmt
  - id: clippy
    resource: https://doc.rust-lang.org/clippy/usage.html
    title: Clippy usage
  - id: api-naming
    resource: https://rust-lang.github.io/api-guidelines/naming.html
    title: Rust API naming
  - id: api-types
    resource: https://rust-lang.github.io/api-guidelines/type-safety.html
    title: Rust API type safety
  - id: api-docs
    resource: https://rust-lang.github.io/api-guidelines/documentation.html
    title: Rust API documentation
  - id: borrowing
    resource: https://doc.rust-lang.org/book/ch04-02-references-and-borrowing.html
    title: References and borrowing
  - id: error-handling
    resource: https://doc.rust-lang.org/book/ch09-03-to-panic-or-not-to-panic.html
    title: When to return an error or panic
  - id: tokio-locks
    resource: https://tokio.rs/tokio/tutorial/shared-state
    title: Shared state in Tokio
  - id: tokio-blocking
    resource: https://docs.rs/tokio/latest/tokio/task/fn.spawn_blocking.html
    title: Running blocking work in Tokio
  - id: rust-tests
    resource: https://doc.rust-lang.org/book/ch11-03-test-organization.html
    title: Rust test organization
---

# Rust Clean Code

Apply these rules alongside the [shared clean code rules](index.md#shared-rules) when implementing or reviewing Rust in `strix-hub` and `strix-app`. Both crates use Rust edition 2024. [Workspace manifest](../../../Cargo.toml).

## Implementation Rules

Each rule is a checklist line you can scan before coding and tick before opening a PR. The bullets under it hold the detail and the reason. Skip the bullets when the headline is enough. Clippy checks part of some rules, and CI fails on a violation. See [Lint Coverage](#lint-coverage) for what it checks and what review still has to cover.

### Structure and reuse

- [ ] **1. Put each rule in the module that owns it.**
  - Reuse the existing domain operation at its normal entry point.
  - HTTP, MCP and Tauri adapters only decode requests and map responses. Provider CLI details stay in the provider adapter.
  - Keep items private and widen visibility only for a caller that needs it.
  - Keep request, response, storage and provider contracts unchanged in a refactor. [Repository map](../../architecture/technical-spec.md#2-repository-map)
- [ ] **2. Split by responsibility.**
  - Split a module that mixes responsibilities, or a function with separate load, validate, apply and notify steps, along those seams.
  - Keep `mod.rs` as the root that re-exports names other modules use, and put tests in a sibling `tests.rs`.
  - Run split steps inside the caller's transaction so commit and wake order do not change.
  - CI fails on a production function over 100 lines or with a cognitive complexity over 25. Split it along a real seam. If no seam exists, keep it whole with `#[expect(..., reason = "...")]` instead of moving lines into a helper that has no purpose of its own. [Permission modules](../../architecture/technical-spec.md#permission-modules) · [Agent modules](../../architecture/technical-spec.md#agent-modules)
- [ ] **3. Reuse before adding a helper.**
  - Search the crate for a helper with the same name or purpose first.
  - Before merging near-duplicates, compare observable behavior such as truncation length and error text. [Three `one_line` variants](../../../crates/hub/src/tasks/mod.rs)

### Types and state

- [ ] **4. Express invariants with types.**
  - `Option<T>` for valid absence, `Result<T, E>` for fallible work, an enum for a closed set, a newtype for values that could be confused.
  - Decode and validate external input at its boundary, then pass the typed value inward.
  - Preserve the serialized form where compatibility matters.[^api-types][^error-handling]
- [ ] **5. Choose each closed set in one place.**
  - Decide per provider, status or decision in one dispatch surface with an exhaustive `match` and no `_` arm, so a new variant fails to compile until every case is handled.
  - Do not repeat the same `match` in several modules. [Provider dispatch](../../../crates/hub/src/agents/providers/mod.rs)
- [ ] **6. Give stored state one writer.**
  - Decide each change in one pure function and write it in one place. Add a test that fails when other code writes the column.
  - An enum that mirrors a column covers every value its `CHECK` constraint allows in `db/schema.sql`. Test that each value round-trips. [Task status](../../../crates/hub/src/tasks/status.rs)

### Errors, ownership and concurrency

- [ ] **7. Make failures actionable.**
  - Propagate recoverable errors with `?` and add context that names the failed operation or resource.
  - Keep typed errors when callers must tell cases apart, and map errors to the existing boundary response.
  - At the HTTP boundary, return `400` only for invalid input, `404` for a missing resource and `500` for database, storage I/O or background-task failures. Log the static error kind, not the payload. [HTTP API errors](../../architecture/technical-spec.md#5-http-api-api)
  - Reserve panics for tests and programmer invariants, and state why a production invariant holds. Production code does not call `unwrap()` or `expect()`.
  - Acquire a `std::sync::Mutex` through `crate::lock_or_recover` so a panic in one turn or request does not poison the lock for the whole Hub. [Panic policy](../../architecture/technical-spec.md#poisoned-mutex-and-panic-policy) · [`sync.rs`](../../../crates/hub/src/sync.rs)
  - Account for every discarded error.[^error-handling]
- [ ] **8. Keep locks, transactions and task lifetimes explicit.**
  - Release synchronous lock guards before `.await`, keep critical sections short and follow the documented lock order.
  - Move blocking work off async executor threads and give long-running work a cancellation path.
  - Use a transaction for writes that succeed together, and publish events about persisted changes after commit.
  - For a waiter that receives a decision, register it before releasing the lock, claim it only after commit and wake the agent after releasing the connection lock. When several waiters can expire, only the last one closes the request.
  - For a temporary file that holds configuration or credentials, build the command first, then create the file with `create_new` and mode `0600` on Unix. Hold it in a guard that deletes it on every exit path, and remove orphaned files at startup. [`TempMcpConfig`](../../architecture/technical-spec.md#6-agents-launched-by-strix-agents)
  - For retryable work, check that a repeated call cannot duplicate side effects.[^tokio-locks][^tokio-blocking] [Permissions and Approval](../../domain/permissions.md) · [Migration rules](../agent-guidance.md#change-the-repository-and-update-documentation)
- [ ] **9. Borrow when the caller keeps ownership.**
  - Accept `&str`, `&Path` or a slice for read-only input. Take ownership for storage and moves into tasks.
  - Before adding a clone, check where ownership actually changes.[^borrowing]
- [ ] **10. Follow Rust conventions.**
  - Standard casing, an exhaustive `match` when each variant needs a decision, and `rustfmt` for layout.
  - Add a trait or generic only when a concrete caller needs it.[^rust-style][^api-naming]

### Observability and documentation

- [ ] **11. Make behavior observable.**
  - Log each persisted state change, process or provider boundary, handled failure and blocking decision with `tracing`.
  - Levels: `debug` for expected state changes, `info` for turn, process and permission decisions, `warn` for recovered failures.
  - Put the message first. Attach `room`, `member`, `task` and `request` as fields.
  - Log names, IDs, counts and outcomes. Never log tokens, commands, message bodies, notes or task titles. For a type that may hold free text, log a static name, not its `Debug` output.
  - Test each new event: capture the output, assert the fields and the absence of private text, and enable debug callsites first so the test stays stable in parallel runs. [Local logs](../../architecture/technical-spec.md#local-logs) · [Status change log test](../../../crates/hub/src/tasks/tests.rs)
- [ ] **12. Document public API contracts and unsafe code.**
  - In new public API docs, describe error, panic and safety conditions.
  - At each new `unsafe` block, explain how the caller or surrounding code meets its safety requirements.[^api-docs]

### Refactoring

- [ ] **13. Refactor in reviewable commits.**
  - First commit: tests that lock current behavior and pass on the base branch.
  - A `Move:` commit changes only `mod`, `use`, visibility and paths, never a function body.
  - A `Refactor:` commit changes logic. Tests pass after every commit.
  - After moving or splitting a file, update every documentation link that pointed to a moved item, including playbook examples and the [repository map](../../architecture/technical-spec.md#2-repository-map).

## Verification

Run checks from the workspace root. Choose the affected package and tests. Use the workspace scope for changes shared by both crates. [Quality Gates](../agent-guidance.md#quality-gates) says when to run the full suite.

```sh
cargo fmt --all --check
cargo clippy -p strix-hub --all-targets -- -D warnings
cargo test -p strix-hub --lib tasks::
```

The last command runs only the tests under the `tasks` module. Replace `tasks::` with the module or test name that covers your change.

- [CI](../../../.github/workflows/ci.yml) runs the format check, then Clippy with `-D warnings` and the tests for the whole workspace on Ubuntu and Windows. It runs on pull requests and pushes to `main`, with a pinned Rust version. Lint levels live in `[workspace.lints]` in the root `Cargo.toml`.
- Check new or edited code against `rustfmt` and fix compiler and Clippy warnings in the change. If a lint exception is needed, apply it at the smallest scope and explain the reason.[^rustfmt][^clippy]
- Give each regression case a distinct failure it can catch. Extend existing tests first and combine cases that exercise the same behavior with different inputs. Keep tests at multiple layers when each verifies a distinct contract, such as domain state and HTTP serialization. Write test names, descriptions, and diagnostics in English. Keep multilingual fixtures when they exercise Unicode or compatibility with stored data. Assert observable results and affected state, including rollback, retry, and concurrent execution where relevant.[^rust-tests] [Strix test map](../../architecture/technical-spec.md#2-repository-map).
- Code under `#[cfg(windows)]` or `#[cfg(unix)]` is not compiled or linted on the other platform. When you edit it, read it by hand for the same rules and let the Windows CI job confirm it.
- Record the commands and outcomes in the review handoff. Name any platform-specific check that could not run. [Shared testing instructions](../agent-guidance.md#testing).

### Lint Coverage

The lint levels are in [`Cargo.toml`](../../../Cargo.toml), and the disallowed methods and test settings are in [`clippy.toml`](../../../clippy.toml). Review covers the other rules and the last column.

| Rule | Lints | Still needs review |
| --- | --- | --- |
| 1 | `unreachable_pub` | Whether the rule lives in the right module |
| 2 | `too_many_lines`, `cognitive_complexity` | Whether each helper has its own responsibility |
| 5 | `match_wildcard_for_single_variants` | A `_` arm that hides several variants |
| 7 | `unwrap_used`, `expect_used`, `panic`, `unreachable`, `todo`, `unimplemented`, `unused_result_ok`, `disallowed_methods` for `Mutex::lock` | Error context, HTTP status and why a discarded error is safe |
| 8 | `await_holding_lock` | Lock order, transactions, cancellation and retries |
| 11 | `print_stdout`, `print_stderr`, `dbg_macro` | Missing events and private text in log fields |
| 12 | `undocumented_unsafe_blocks`, `missing_safety_doc` | Whether the stated safety reason is true |
| Exceptions | `allow_attributes_without_reason` | Whether the reason still holds |

- CI lints on Ubuntu and Windows. Code for macOS only, such as `#[cfg(target_os = "macos")]`, is linted only when someone runs Clippy on a Mac.
- `clippy::unreachable` misses a bare `=> unreachable!(),` arm in `tokio::select!`. State the invariant in a comment there.
- Tests may panic, print, lock directly and run long scenarios. `lib.rs` and the files in `crates/hub/tests/` declare those exceptions.
- Prefer `#[expect]` to `#[allow]`, because it warns once the exception is no longer needed.
- Before adding a lint, count its violations on Linux or macOS and on Windows. Leave it out if most of them are correct code. `wildcard_enum_match_arm`, for example, mostly flags matches on `serde_json::Value` and other external enums.

### Review Workflow

1. Start from the repository instructions and identify the affected Rust crate and its normal entry point. [Shared agent guide](../agent-guidance.md).
2. Trace the contracts the caller relies on and check the paths where the operation can fail or repeat.
3. Walk the [implementation rules](#implementation-rules) checklist against the diff and cite the rule number, such as `rule 8`, in each finding. Report the rules you checked that found nothing.
4. Check that new state changes, boundaries, failures and blocking decisions log their identifying fields, and that no log field can carry a secret or free text.
5. Run the format check, lints, and tests for the affected code. Review the diff and report the observed results.
6. For a refactor, check that pure moves are in separate commits from logic changes and that the tests pass after every commit.

### Example for a Room Pin Refactor

1. The client sends `POST /api/rooms/{code}/pin` with `pinned: true`. The HTTP handler decodes the boolean and calls `Hub::set_pinned(code, true)`. SQLite updates the matching open room and the HTTP API returns `{"ok":true}` on success.
2. The client sends `GET /api/rooms`. `list_rooms()` reads the pinned flag and orders open rooms by pin and recency. With two open rooms and only the older room pinned, the older room appears first with `pinned: true`.

See the [HTTP handler](../../../crates/hub/src/transport/api/rooms.rs) and [Hub room operations](../../../crates/hub/src/hub/rooms.rs).

| Existing suite | Setup and action | Expected result |
| --- | --- | --- |
| [HTTP E2E](../../../crates/hub/tests/e2e.rs) | Start the in-memory Hub, create an older and a newer room over HTTP, then pin the older room and fetch the list. | The older room is first and its JSON `pinned` field is `true`. The MCP tool list contains no pin tool. |
| [Hub unit tests](../../../crates/hub/src/hub/tests.rs) | Set deterministic room timestamps, then pin and unpin a room. Close another room and attempt to pin it and a missing room. | Pinning moves the room first and unpinning restores recency order. Both the closed room and missing room operations return errors. |

```sh
cargo test -p strix-hub --test e2e user_pins_a_room_through_the_api_only -- --exact
cargo test -p strix-hub --lib pin_and_recent_order
```

[^rust-style]: [Rust Style Guide](https://doc.rust-lang.org/style-guide/).
[^rustfmt]: [Verifying formatting with rustfmt](https://github.com/rust-lang/rustfmt#verifying-code-is-formatted).
[^clippy]: [Clippy usage](https://doc.rust-lang.org/clippy/usage.html).
[^api-naming]: [Rust API naming](https://rust-lang.github.io/api-guidelines/naming.html).
[^api-types]: [Rust API type safety](https://rust-lang.github.io/api-guidelines/type-safety.html).
[^api-docs]: [Rust API documentation](https://rust-lang.github.io/api-guidelines/documentation.html).
[^borrowing]: [References and borrowing](https://doc.rust-lang.org/book/ch04-02-references-and-borrowing.html).
[^error-handling]: [When to return an error or panic](https://doc.rust-lang.org/book/ch09-03-to-panic-or-not-to-panic.html).
[^tokio-locks]: [Shared state in Tokio](https://tokio.rs/tokio/tutorial/shared-state).
[^tokio-blocking]: [Running blocking work in Tokio](https://docs.rs/tokio/latest/tokio/task/fn.spawn_blocking.html).
[^rust-tests]: [Rust test organization](https://doc.rust-lang.org/book/ch11-03-test-organization.html).
