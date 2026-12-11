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

Apply these rules when implementing or reviewing Rust in `strix-hub` and `strix-app`. Both crates use Rust edition 2024. [Workspace manifest](../../Cargo.toml).

## Implementation Rules

1. **Put each rule in the module that owns it.** Follow the normal entry point and reuse the existing domain operation. Keep request decoding and response mapping in HTTP, MCP, or Tauri adapters. Keep provider CLI details in the corresponding adapter. Default to private visibility and widen it only for a caller that needs it. Preserve existing request, response, storage, and provider contracts for refactors. [Strix repository map](../architecture/technical-spec.md#2-repository-map).
2. **Make control flow easy to follow.** Name functions and values with domain terms and standard Rust casing. Use a guard clause for an early exit and an exhaustive `match` when each variant needs a decision. Extract a helper when its name captures a distinct operation or it centralizes a shared invariant. Introduce a trait or generic when it serves a concrete caller need. Use the default Rust style and let `rustfmt` handle layout.[^rust-style][^api-naming]
3. **Express invariants with types.** Use `Option<T>` for valid absence and `Result<T, E>` for fallible operations. Use an enum for a closed set of states and a newtype when callers could confuse values with the same representation. Decode and validate external input at its boundary, then pass the typed value into domain code. Preserve the existing serialized form where compatibility matters.[^api-types][^error-handling]
4. **Borrow when the caller keeps ownership.** Accept `&str`, `&Path`, or a slice for read-only inputs when appropriate. Take ownership for storage, moves into tasks, and other operations that need it. When adding a clone or allocation, check where ownership actually changes.[^borrowing]
5. **Make failures actionable.** Propagate recoverable errors with `?` and add context where it identifies the failed operation or resource. Follow the module's error convention and keep typed errors when callers need to distinguish cases. Map errors to the existing boundary response. Reserve panics for tests and programmer invariants. For an invariant in production code, state why it holds where the compiler cannot prove it. Account for discarded errors and log actionable failures where they are handled.[^error-handling]
6. **Keep locks, transactions, and task lifetimes explicit.** Release synchronous lock guards before `.await` and keep critical sections short. Follow the documented lock order. Move potentially blocking work off async executor threads and give long-running work an explicit cancellation path. Use a transaction for writes that must succeed together, and publish events that report persisted changes after commit. When changing retryable work, check whether a repeated call can duplicate side effects. Follow the shared migration rules for schema changes.[^tokio-locks][^tokio-blocking] [Permissions and Approval](../domain/permissions.md) · [Shared agent guide](agent-guidance.md#change-the-repository-and-update-documentation).
7. **Document contracts and hidden constraints.** Write comments in English. Explain invariants, lock ordering, compatibility constraints, and the reason for a surprising choice. In new public API docs, describe applicable error, panic, and safety conditions. At each new `unsafe` block, explain how the caller or surrounding code satisfies its safety requirements.[^api-docs] [Shared agent guide](agent-guidance.md#change-the-repository-and-update-documentation).

## Verification

Run checks from the workspace root. Choose the affected package and tests. Use the workspace scope for changes shared by both crates.

```sh
cargo fmt --all --check
cargo clippy -p strix-hub --all-targets
cargo test -p strix-hub
```

- Check new or edited code against `rustfmt` and address new compiler or Clippy warnings in the change. Compare any existing diagnostics with the baseline and keep unrelated formatting out of the diff. If a lint exception is needed, apply it at the smallest scope and explain the reason.[^rustfmt][^clippy]
- Give each regression case a distinct failure it can catch. Extend existing tests first and combine cases that exercise the same behavior with different inputs. Keep tests at multiple layers when each verifies a distinct contract, such as domain state and HTTP serialization. Write test names, descriptions, and diagnostics in English. Keep multilingual fixtures when they exercise Unicode or compatibility with stored data. Assert observable results and affected state, including rollback, retry, and concurrent execution where relevant.[^rust-tests] [Strix test map](../architecture/technical-spec.md#2-repository-map).
- Record the commands and outcomes in the review handoff. Name any platform-specific check that could not run. [Shared testing instructions](agent-guidance.md#testing).

### Review Workflow

```mermaid
sequenceDiagram
    participant A as Author
    participant G as Shared agent guide
    participant R as Rust clean code playbook
    participant V as Cargo and affected tests
    A->>G: Open repository instructions
    G-->>A: Link to Rust rules
    A->>R: Check entry point, contracts, and risk
    A->>V: Check format, lints, and affected behavior
    V-->>A: Return diagnostics and test results
    A->>R: Confirm diff and report check outcomes
```

### Example for a Room Pin Refactor

The existing HTTP handler decodes a boolean and calls `Hub::set_pinned`. The Hub updates only open rooms. The rooms list reads back the pinned flag and orders pinned rooms first. [HTTP handler](../../crates/hub/src/transport/api.rs) · [Hub room operations](../../crates/hub/src/hub.rs).

```mermaid
sequenceDiagram
    participant C as HTTP client
    participant A as Hub HTTP API
    participant H as Hub
    participant D as SQLite
    C->>A: POST /api/rooms/{code}/pin with pinned=true
    A->>H: set_pinned(code, true)
    H->>D: Update matching open room
    D-->>H: Rows updated
    H-->>A: Success
    A-->>C: JSON with ok=true
    C->>A: GET /api/rooms
    A->>H: list_rooms()
    H->>D: Read open rooms ordered by pin and recency
    D-->>H: Room data
    H-->>A: Room list
    A-->>C: First room matches code and has pinned=true
```

| Existing suite | Setup and action | Expected result |
| --- | --- | --- |
| [HTTP E2E](../../crates/hub/tests/e2e.rs) | Start the in-memory Hub, create an older and a newer room over HTTP, then pin the older room and fetch the list. | The older room is first and its JSON `pinned` field is `true`. The MCP tool list contains no pin tool. |
| [Hub unit tests](../../crates/hub/src/hub.rs) | Set deterministic room timestamps, then pin and unpin a room. Close another room and attempt to pin it and a missing room. | Pinning moves the room first and unpinning restores recency order. Both the closed room and missing room operations return errors. |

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
