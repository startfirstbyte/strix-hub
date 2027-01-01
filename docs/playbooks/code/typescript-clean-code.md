---
type: Playbook
title: TypeScript clean code
description: Implementation and review rules for the Strix React frontend.
tags: [typescript, react, frontend, development, review]
status: stable
sources:
  - id: ts-narrowing
    resource: https://www.typescriptlang.org/docs/handbook/2/narrowing.html
    title: TypeScript narrowing
  - id: rules-of-hooks
    resource: https://react.dev/reference/rules/rules-of-hooks
    title: Rules of Hooks
  - id: use-effect
    resource: https://react.dev/reference/react/useEffect
    title: useEffect
  - id: no-effect
    resource: https://react.dev/learn/you-might-not-need-an-effect
    title: You might not need an effect
  - id: preserve-state
    resource: https://react.dev/learn/preserving-and-resetting-state
    title: Preserving and resetting state
  - id: tauri-events
    resource: https://v2.tauri.app/develop/calling-frontend/
    title: Calling the frontend from Rust
---

# TypeScript Clean Code

Apply these rules alongside the [shared clean code rules](index.md#shared-rules) when implementing or reviewing `.ts` and `.tsx` code in `src/`. [TypeScript configuration](../../../tsconfig.json).

## Implementation Rules

Each rule is a checklist line you can scan before coding and tick before opening a PR. The bullets under it hold the detail and the reason. Skip the bullets when the headline is enough.

### Naming and modules

- [ ] **1. Name things by their role.**
  - `PascalCase` for React components and types, `camelCase` for functions, variables and props, `UPPER_SNAKE_CASE` for module constants such as `INITIAL_LOGIN`.
  - Start custom hooks with `use`, callback props with `on`, and event handlers with an action name such as `submitCode`.
  - Keep existing field names where they are part of a serialized contract. [Provider sign-in](../../../src/components/workspace/providerLogin.ts) · [Hub API modules](../../../src/lib/api/members.ts)
- [ ] **2. Follow the file and import conventions.**
  - Use `.tsx` for files that contain JSX and `.ts` for the rest. Match the main component's name in its file name.
  - Use two spaces, double quotes for ordinary strings and semicolons in new code. Follow the surrounding layout and limit formatting edits to the change.
  - Group package imports before local imports, mark type-only imports with `import type` or an inline `type` specifier, and export a symbol only when another module needs it.
- [ ] **3. Keep code with the feature that owns it.**
  - Keep screen-specific components and pure helpers with their feature. Use `src/lib/` for shared utilities and API bindings, and reuse the refresh hooks in `src/stores/` where their behavior fits.
  - Split out a component or hook when it owns a distinct piece of UI or lifecycle. Keep a helper local until it has a clear reason to move. [Frontend map](../../architecture/technical-spec.md#11-frontend-src)

### Types and data contracts

- [ ] **4. Express states with types.**
  - Let TypeScript infer simple local values. Type props, shared payloads and function boundaries where the annotation clarifies the contract, and reuse existing types such as `Provider` and `RoomInfo`.
  - Use a discriminated union for states that need different data, and handle every variant when branching on it.[^ts-narrowing] [Sign-in state](../../../src/components/workspace/providerLogin.ts)
- [ ] **5. Mirror each closed set of the Hub once.**
  - A union such as `RoomPermissionMode` or `PermissionDecision` mirrors the Rust enum behind it. Keep one definition in the matching module under `src/lib/api/` and import it from `src/lib/api.ts`.
  - Branch on it with an exhaustive `switch` that ends in a `never` check, so a new Hub value fails the type check until every case is handled.
  - Mark values the Hub still reads but no longer offers as legacy, and keep them out of new choices. For example, a room without a stored permission mode returns `null`, which is typed but never offered as a choice. [Room API](../../../src/lib/api/rooms.ts)
- [ ] **6. Validate untrusted input at its boundary.**
  - Use `unknown` for untyped input and narrow it before use. Prefer explicit null checks to non-null assertions.
  - Keep type assertions narrow and explain the invariant they rely on. `invoke<T>` and annotations are compile-time contracts only.
- [ ] **7. Call the Hub through the typed adapter.**
  - Reuse the typed `hub` methods exported by `src/lib/api.ts`. Keep endpoint paths, argument serialization and identifier encoding in the resource modules of `src/lib/api/`.
  - Compare every changed payload with its Rust command or Hub route.
  - Preserve the difference between an omitted field, an explicit `null`, and values such as `false`, `0` and `""`. For example, `updateMemberLabels` sends `null` when a caller clears a value and omits fields that are `undefined`. [Member API](../../../src/lib/api/members.ts) · [Tauri bridge](../../../src-tauri/src/lib.rs)

### React components and state

- [ ] **8. Keep hooks and rendering pure.**
  - Call hooks at the top level of components and custom hooks, before any conditional return, and keep rendering free of side effects.
  - Run user-triggered work in event handlers. Use effects only to synchronize with external systems such as timers or Tauri events.
  - Include the reactive dependencies the setup uses, and return a cleanup that undoes the setup.[^rules-of-hooks][^use-effect]
- [ ] **9. Keep state where it is owned.**
  - Keep state with the nearest component that owns it, and lift it only where callers need a shared source of truth.
  - Derive display values from props and state during render. Use immutable updates and a functional setter when the next value depends on the previous one. Use a pure reducer when events drive several related transitions.[^no-effect] [Sign-in reducer](../../../src/components/workspace/providerLogin.ts)
- [ ] **10. Keep fast-changing state in the leaf that edits it.**
  - Keep text the user is typing, and other per-keystroke state, inside the component that edits it. A parent that owns it re-renders every list below it on each key press.
  - When a component belongs to one identity, such as a room `code`, give it a `key` for that identity. Remounting resets its state, so you do not need an effect that resets state on change.[^preserve-state] [Room chat](../../../src/components/workspace/Room.tsx) · [Composer](../../../src/components/workspace/chat/Composer.tsx)
- [ ] **11. Show loading, failure and empty states separately.**
  - Every read renders a loading state until the first success, a failure that names the read, and an empty state. Never show a failed or pending read as an empty or healthy view.
  - Keep a read error on screen until a read succeeds, so a retry does not flicker between error and loading. Use `useStickyError` for this.
  - Disable a decision control while its request is pending, and keep an action error dismissible. [Read states](../../../src/stores/hubQueries.ts) · [Room messages](../../../src/components/workspace/useRoomMessages.ts) · [Chat state tests](../../../src/components/workspace/ChatStates.test.mjs)
- [ ] **12. Keep lists and controls accessible.**
  - Use stable domain identifiers for list keys when rows can move, appear or disappear.
  - Prefer native buttons, links, labels and form controls. Give icon-only controls an accessible name, and preserve focus and keyboard behavior when you change an interactive control.

### Async work and errors

- [ ] **13. Make background work and failures explicit.**
  - Await work when a later step depends on it. For intentional background work, handle rejection in the code that owns it or document why failure is harmless.
  - Keep recoverable errors visible, reset pending state on success and failure, and guard against duplicate submissions that could repeat a side effect.
- [ ] **14. Scope async results and clean up.**
  - Scope async results to the request, room or session that owns them. Abort work where the API supports it, or ignore stale results before they update state.
  - Cover success, failure and cleanup when you add a guard.
  - Unsubscribe from listeners and clear timers at lifecycle boundaries. If registration is asynchronous, account for cleanup before it resolves.[^tauri-events] [Connections](../../../src/components/workspace/Connections.tsx)

### Refactoring

- [ ] **15. Refactor in reviewable commits.**
  - First commit: tests that lock current behavior and pass on the base branch. Move logic into a pure helper or reducer first when a component has no test seam.
  - A `Move:` commit changes only imports, paths and file locations, never a function body.
  - A `Refactor:` commit changes logic. Tests and the build pass after every commit.
  - Keep props, rendered output and Hub payloads unchanged in a pure move.
  - After moving or splitting a file, update every documentation link that pointed to a moved item, including playbook examples and the [frontend map](../../architecture/technical-spec.md#11-frontend-src). [Chat split](../../../src/components/workspace/chat/Timeline.tsx)

## Verification

Run these checks from the repository root when changing frontend code. [Quality Gates](../agent-guidance.md#quality-gates) says when to run the full suite.

```sh
npm run lint
npm run typecheck
node --test src/components/workspace/providerLogin.test.mjs
```

The last command runs one test file. Replace it with the files that cover your change.

- `npm run build` runs the TypeScript check and Vite production build. Run it when the change touches the Vite configuration, dependencies or assets. `npm run typecheck` checks types alone with TypeScript 7. A bare `npx tsc` runs the TypeScript 6 package that lint needs. Keep the strict compiler options in [tsconfig.json](../../../tsconfig.json) in effect. `npm test` runs the existing Node tests in `src/**/*.test.mjs`. [Package scripts](../../../package.json).
- `npm run lint` runs ESLint with the TypeScript and `react-hooks` rules and fails on warnings. It checks correctness and tangled control flow, not formatting. It rejects nested ternaries, functions above complexity 15 and blocks nested deeper than 4. Fix what it reports, or disable one line and give the reason after `--`. The `.mjs` tests are linted too. [ESLint configuration](../../../eslint.config.js).
- [eslint-suppressions.json](../../../eslint-suppressions.json) is empty: no violation of the control flow limits is suppressed there. Do not add entries to it. If an older branch still lists one, fix it and run `npx eslint . --prune-suppressions`, because lint fails while an unused suppression remains.
- Extend the nearest existing test when changing a reducer or pure helper. Assert a visible result or state transition and exercise a failure path when it has distinct behavior. For changes that rely on Tauri, supplement unit tests with an affected desktop scenario through the UI. Report which checks were run and their outcomes.

### Review Workflow

1. Start from the repository instructions and identify the screen, hook or `src/lib/` module the change touches. [Shared agent guide](../agent-guidance.md)
2. Trace the data the component reads and the Hub call it makes. Check the loading, failure and empty states, and the paths where the call can fail or repeat.
3. Walk the [implementation rules](#implementation-rules) checklist against the diff and cite the rule number, such as `rule 11`, in each finding. Report the rules you checked that found nothing.
4. Check that new closed sets mirror their Hub enum once and that every branch on them is exhaustive.
5. Run the lint, the type check and the tests that cover the change, review the diff and report the observed results.
6. For a refactor, check that pure moves are in separate commits from logic changes and that the build and tests pass after every commit.

### Example for a Provider Sign-in Change

[`Connections`](../../../src/components/workspace/Connections.tsx) passes [`defaultLoginTransport`](../../../src/lib/login.ts) to [`useProviderLogin`](../../../src/components/workspace/connections/useProviderLogin.ts). The hook filters Tauri `login-event` payloads by provider and session before dispatching actions to `loginReducer`. The default transport delegates commands to the [Hub API](../../../src/lib/api.ts).

1. When the user selects **Sign in**, the hook dispatches `start`. It calls `transport.startLogin(provider, session)`, which invokes Tauri's `start_login`.
2. When the active session receives `needs_code`, the hook dispatches that action and the screen shows code entry. Submitting the code dispatches `submit` and calls `transport.sendLoginInput(provider, input)`, which invokes `send_login_input`.
3. If the provider asks again, another `needs_code` event for the active session re-enables code entry.
4. If the user selects **Cancel**, the hook clears the active session and dispatches `cancel`. It calls `transport.cancelLogin(provider)`, which invokes `cancel_login`. The hook ignores a later `done` event from the cleared session.

| Check | Setup and action | Expected result |
| --- | --- | --- |
| [Reducer tests](../../../src/components/workspace/providerLogin.test.mjs) | Start a sign-in, receive `needs_code`, submit, and receive `needs_code` again. | The phase returns from `submitting` to `code` with the latest `optional` flag. |
| [Reducer tests](../../../src/components/workspace/providerLogin.test.mjs) | Start and cancel a sign-in, then dispatch a late successful `done`. | The phase remains `error` with `Sign-in cancelled.` |
| Desktop smoke check | Open **Connections** in the desktop app. Start sign-in for an installed provider that asks for a code. Submit a code the provider rejects and wait for it to prompt again. Cancel the attempt and start another. | Code entry is available again after the repeated prompt. Cancellation is visible and a late event from the first attempt leaves the new attempt's panel unchanged. |

Run the focused reducer cases with `node --test src/components/workspace/providerLogin.test.mjs`. Use the [desktop setup](../../../README.md#desktop-app) for the UI scenario.

[^ts-narrowing]: [TypeScript narrowing](https://www.typescriptlang.org/docs/handbook/2/narrowing.html).
[^rules-of-hooks]: [Rules of Hooks](https://react.dev/reference/rules/rules-of-hooks).
[^use-effect]: [useEffect](https://react.dev/reference/react/useEffect).
[^no-effect]: [You might not need an effect](https://react.dev/learn/you-might-not-need-an-effect).
[^preserve-state]: [Preserving and resetting state](https://react.dev/learn/preserving-and-resetting-state).
[^tauri-events]: [Calling the frontend from Rust](https://v2.tauri.app/develop/calling-frontend/).
