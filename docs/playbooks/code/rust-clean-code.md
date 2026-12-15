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

1. **Put each rule in the module that owns it.** Follow the normal entry point and reuse the existing domain operation. Keep request decoding and response mapping in HTTP, MCP, or Tauri adapters. Keep provider CLI details in the corresponding adapter. Default to private visibility and widen it only for a caller that needs it. Preserve existing request, response, storage, and provider contracts for refactors. [Strix repository map](../../architecture/technical-spec.md#2-repository-map).
2. **Use familiar Rust conventions.** Use standard Rust casing and an exhaustive `match` when each variant needs a decision. Introduce a trait or generic when it serves a concrete caller need. Let `rustfmt` handle layout.[^rust-style][^api-naming]
3. **Express invariants with types.** Use `Option<T>` for valid absence and `Result<T, E>` for fallible operations. Use an enum for a closed set of states and a newtype when callers could confuse values with the same representation. Decode and validate external input at its boundary, then pass the typed value into domain code. When a stored state has transition rules, decide each change in one pure function and write it in one place, then add a test that fails when other code writes the column. Preserve the existing serialized form where compatibility matters.[^api-types][^error-handling] [Task status](../../../crates/hub/src/tasks/status.rs).
4. **Borrow when the caller keeps ownership.** Accept `&str`, `&Path`, or a slice for read-only inputs when appropriate. Take ownership for storage, moves into tasks, and other operations that need it. When adding a clone or allocation, check where ownership actually changes.[^borrowing]
5. **Make failures actionable.** Propagate recoverable errors with `?` and add context where it identifies the failed operation or resource. Follow the module's error convention and keep typed errors when callers need to distinguish cases. Map errors to the existing boundary response. Reserve panics for tests and programmer invariants. For an invariant in production code, state why it holds where the compiler cannot prove it. Account for discarded errors and log actionable failures where they are handled.[^error-handling]
6. **Keep locks, transactions, and task lifetimes explicit.** Release synchronous lock guards before `.await` and keep critical sections short. Follow the documented lock order. Move potentially blocking work off async executor threads and give long-running work an explicit cancellation path. Use a transaction for writes that must succeed together, and publish events that report persisted changes after commit. When changing retryable work, check whether a repeated call can duplicate side effects. Follow the shared migration rules for schema changes.[^tokio-locks][^tokio-blocking] [Permissions and Approval](../../domain/permissions.md) · [Shared agent guide](../agent-guidance.md#change-the-repository-and-update-documentation).
7. **Make behavior observable.** Log each persisted state change, process or provider boundary, handled failure, and decision that blocks an agent, with `tracing`. Use `debug` for expected state changes, `info` for turn, process and permission decisions, and `warn` for failures the code recovers from. Put the message text first and attach the identifiers that locate the event (`room`, `member`, `task`, `request`) as fields. Log names, IDs, counts and outcomes, never tokens, commands, message bodies, notes or task titles. When a type may hold free text, log a static name instead of its `Debug` output. Cover each new event with a test that captures the output, asserts the fields, and asserts that private text is absent. Enable debug callsites first so the test stays deterministic under parallel execution. [Local logs](../../architecture/technical-spec.md#local-logs) · [Status change log test](../../../crates/hub/src/tasks/mod.rs).
8. **Document public API contracts and unsafe code.** In new public API docs, describe applicable error, panic, and safety conditions. At each new `unsafe` block, explain how the caller or surrounding code satisfies its safety requirements.[^api-docs]

## Verification

Run checks from the workspace root. Choose the affected package and tests. Use the workspace scope for changes shared by both crates.

```sh
cargo fmt --all --check
cargo clippy -p strix-hub --all-targets -- -D warnings
cargo test -p strix-hub
```

- [CI](../../../.github/workflows/ci.yml) runs the format check, then Clippy with `-D warnings` and the tests for the whole workspace on Ubuntu and Windows. It runs on pull requests and pushes to `main`, with a pinned Rust version. Lint levels live in `[workspace.lints]` in the root `Cargo.toml`.
- Check new or edited code against `rustfmt` and fix compiler and Clippy warnings in the change. If a lint exception is needed, apply it at the smallest scope and explain the reason.[^rustfmt][^clippy]
- Give each regression case a distinct failure it can catch. Extend existing tests first and combine cases that exercise the same behavior with different inputs. Keep tests at multiple layers when each verifies a distinct contract, such as domain state and HTTP serialization. Write test names, descriptions, and diagnostics in English. Keep multilingual fixtures when they exercise Unicode or compatibility with stored data. Assert observable results and affected state, including rollback, retry, and concurrent execution where relevant.[^rust-tests] [Strix test map](../../architecture/technical-spec.md#2-repository-map).
- Record the commands and outcomes in the review handoff. Name any platform-specific check that could not run. [Shared testing instructions](../agent-guidance.md#testing).

### Review Workflow

1. Start from the repository instructions and identify the affected Rust crate and its normal entry point. [Shared agent guide](../agent-guidance.md).
2. Trace the contracts the caller relies on and check the paths where the operation can fail or repeat.
3. Check that new state changes, boundaries, failures and blocking decisions log their identifying fields, and that no log field can carry a secret or free text.
4. Run the format check, lints, and tests for the affected code. Review the diff and report the observed results.

### Example for a Room Pin Refactor

1. The client sends `POST /api/rooms/{code}/pin` with `pinned: true`. The HTTP handler decodes the boolean and calls `Hub::set_pinned(code, true)`. SQLite updates the matching open room and the HTTP API returns `{"ok":true}` on success.
2. The client sends `GET /api/rooms`. `list_rooms()` reads the pinned flag and orders open rooms by pin and recency. With two open rooms and only the older room pinned, the older room appears first with `pinned: true`.

See the [HTTP handler](../../../crates/hub/src/transport/api.rs) and [Hub room operations](../../../crates/hub/src/hub.rs).

| Existing suite | Setup and action | Expected result |
| --- | --- | --- |
| [HTTP E2E](../../../crates/hub/tests/e2e.rs) | Start the in-memory Hub, create an older and a newer room over HTTP, then pin the older room and fetch the list. | The older room is first and its JSON `pinned` field is `true`. The MCP tool list contains no pin tool. |
| [Hub unit tests](../../../crates/hub/src/hub.rs) | Set deterministic room timestamps, then pin and unpin a room. Close another room and attempt to pin it and a missing room. | Pinning moves the room first and unpinning restores recency order. Both the closed room and missing room operations return errors. |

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
