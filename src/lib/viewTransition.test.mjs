import assert from "node:assert/strict";
import { test } from "node:test";
import { withViewTransition } from "./viewTransition.ts";

const LINUX = "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/60.5 Safari/605.1.15";
const WINDOWS = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/140.0.0.0 Safari/537.36 Edg/140.0.0.0";
const MACOS = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko)";

/** Changes the view once in a fake webview and counts the transitions and the applied changes. */
function changeView(t, { userAgent, reducedMotion = false, supported = true }) {
  const count = { transitions: 0, changes: 0 };
  const document = supported ? { startViewTransition(update) { count.transitions += 1; update(); } } : {};
  const globals = { navigator: { userAgent }, window: { matchMedia: () => ({ matches: reducedMotion }) }, document };
  for (const [name, value] of Object.entries(globals)) {
    const descriptor = Object.getOwnPropertyDescriptor(globalThis, name);
    Object.defineProperty(globalThis, name, { configurable: true, writable: true, value });
    t.after(() => descriptor ? Object.defineProperty(globalThis, name, descriptor) : delete globalThis[name]);
  }
  withViewTransition(() => { count.changes += 1; });
  return count;
}

test("Linux changes the view at once, because WebKitGTK can hang the GPU during a transition", (t) => {
  assert.deepEqual(changeView(t, { userAgent: LINUX }), { transitions: 0, changes: 1 });
});

for (const [name, userAgent] of Object.entries({ Windows: WINDOWS, macOS: MACOS })) {
  test(`${name} animates the view change`, (t) => {
    assert.deepEqual(changeView(t, { userAgent }), { transitions: 1, changes: 1 });
  });
}

test("reduced motion changes the view at once", (t) => {
  assert.deepEqual(changeView(t, { userAgent: WINDOWS, reducedMotion: true }), { transitions: 0, changes: 1 });
});

test("a webview without view transitions changes the view at once", (t) => {
  assert.deepEqual(changeView(t, { userAgent: WINDOWS, supported: false }), { transitions: 0, changes: 1 });
});
