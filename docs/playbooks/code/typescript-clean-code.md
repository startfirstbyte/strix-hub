---
type: Playbook
title: TypeScript clean code
description: Implementation and review conventions for the Strix React frontend.
tags: [typescript, react, frontend, development, review]
status: stable
---

# TypeScript Clean Code

Apply this playbook alongside the [shared clean code rules](index.md#shared-rules) when implementing or reviewing `.ts` and `.tsx` code in `src/`.

## Naming, Formatting, and Modules

- Use `PascalCase` for React components and type names, and `camelCase` for functions, variables, and component props. Start custom hooks with `use`, callback props with `on`, and event handlers with an action name such as `submitCode`. Use `UPPER_SNAKE_CASE` for module constants such as `INITIAL_LOGIN`. Keep existing field names where they are part of a serialized contract. [Provider sign-in](../../../src/components/workspace/providerLogin.ts) · [Hub API](../../../src/lib/api.ts).
- Use `.tsx` for files containing JSX and `.ts` for other TypeScript modules. Match the main component's name in its file name. Use two spaces, double quotes for ordinary strings, and semicolons in new code. Follow the surrounding layout and limit formatting edits to the change.
- Group imports from packages before local imports and mark type-only imports with `import type` or an inline `type` specifier. Follow the existing relative import style. Export symbols when another module needs them.
- Keep screen-specific components and pure helpers with their feature. Use `src/lib/` for shared utilities and API bindings, and reuse the refresh hooks in `src/stores/` where their behavior fits. Split out a component or hook when it owns a distinct piece of UI or lifecycle. Keep a helper local until it has a clear reason to move. [Frontend map](../../architecture/technical-spec.md#11-frontend-src).

## Types and Data Contracts

- Let TypeScript infer straightforward local values. Type component props, shared payloads, and function boundaries where the annotation makes the contract clearer. Reuse existing types such as `Provider` and `RoomInfo`. Use a discriminated union for states with different required data and handle every variant when branching on it. [TypeScript narrowing](https://www.typescriptlang.org/docs/handbook/2/narrowing.html) · [Sign-in state](../../../src/components/workspace/providerLogin.ts).
- Use `unknown` for untyped input and narrow or validate it before use. Prefer explicit null checks to non-null assertions. Keep type assertions narrow and explain any invariant they rely on. Treat `invoke<T>` and type annotations as compile-time contracts and validate untrusted input at the boundary that accepts it.
- Reuse typed `hub` methods in `src/lib/api.ts` for Hub operations. Keep endpoint paths, argument serialization, and identifier encoding in that adapter. Compare every changed payload with its Rust command or Hub route. Preserve the difference between omitted fields, explicit `null`, and values such as `false`, `0`, and `""`. For example, `updateMemberLabels` sends `null` when a caller explicitly clears a value and omits fields that are `undefined`. [Hub API](../../../src/lib/api.ts) · [Tauri bridge](../../../src-tauri/src/lib.rs).

## React Components and State

- Call ordinary hooks at the top level of function components and custom hooks before conditional returns. Keep rendering pure. Run user-triggered work in event handlers and use effects to synchronize with external systems such as timers or Tauri events. Include the reactive dependencies the setup uses. Return cleanup that undoes the setup when dependencies change or the component unmounts. [Rules of Hooks](https://react.dev/reference/rules/rules-of-hooks) · [Effects](https://react.dev/reference/react/useEffect).
- Keep state with the nearest component that owns it and lift it where callers need a shared source of truth. Derive display values from current props and state during render. Use immutable updates and a functional setter when the next value depends on the previous one. Use a pure reducer when events drive several related state transitions. [Derived values and effects](https://react.dev/learn/you-might-not-need-an-effect) · [Sign-in reducer](../../../src/components/workspace/providerLogin.ts).
- Use stable domain identifiers for list keys when rows can move, appear, or disappear. Preserve focus and keyboard behavior when changing interactive controls. Prefer native buttons, links, labels, and form controls. Ensure icon-only controls have an accessible name and keep pending, empty, and error states distinguishable when they affect what the user can do.

## Async Work, Errors, and Events

- Await work when a following step depends on it. For intentional background work, handle rejection in the code that owns the operation or document why failure is harmless. Keep recoverable errors visible and reset pending state on success and failure. Guard against duplicate submissions when they could repeat a side effect.
- Scope async results to the request, room, or session that owns them. Abort work where the API supports it, or ignore stale results before they update state. Cover success, failure, and cleanup paths when adding a guard. Unsubscribe from listeners and clear timers at lifecycle boundaries. If registration is asynchronous, account for cleanup before the registration resolves. [Connections](../../../src/components/workspace/Connections.tsx) · [Tauri frontend events](https://v2.tauri.app/develop/calling-frontend/).

## Verification

Run these checks from the repository root when changing frontend code.

```sh
npm run build
npm test
```

- `npm run build` runs the TypeScript check and Vite production build. Keep the strict compiler options in [tsconfig.json](../../../tsconfig.json) in effect. `npm test` runs the existing Node tests in `src/**/*.test.mjs`. [Package scripts](../../../package.json).
- Extend the nearest existing test when changing a reducer or pure helper. Assert a visible result or state transition and exercise a failure path when it has distinct behavior. For changes that rely on Tauri, supplement unit tests with an affected desktop scenario through the UI. Report which checks were run and their outcomes.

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
