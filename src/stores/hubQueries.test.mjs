import assert from "node:assert/strict";
import { test } from "node:test";
import { parseHTML } from "linkedom";
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";

test("pauses non-critical polls while hidden, slows critical polls to 15 s, and refreshes active queries when visible", async (t) => {
  const { window } = parseHTML("<html><body><div id='root'></div></body></html>");
  let visibility = "visible";
  Object.defineProperty(window.document, "visibilityState", {
    configurable: true,
    get: () => visibility,
  });
  const previousWindow = globalThis.window;
  const previousActEnvironment = globalThis.IS_REACT_ACT_ENVIRONMENT;
  globalThis.window = window;
  globalThis.IS_REACT_ACT_ENVIRONMENT = true;
  t.mock.timers.enable({ apis: ["setInterval"] });

  // Import after setting `globalThis.window` so TanStack Query runs in browser mode and starts poll timers.
  const { HIDDEN_CRITICAL_POLL_MS, useHubQuery } = await import("./hubQueries.ts");
  const { QueryClient, QueryClientProvider, notifyManager } = await import("@tanstack/react-query");
  notifyManager.setScheduler(queueMicrotask);
  const client = new QueryClient({ defaultOptions: { queries: { gcTime: Infinity, retry: false } } });
  const root = createRoot(window.document.getElementById("root"));
  t.after(async () => {
    try {
      await act(async () => root.unmount());
      client.clear();
    } finally {
      globalThis.window = previousWindow;
      globalThis.IS_REACT_ACT_ENVIRONMENT = previousActEnvironment;
    }
  });

  let nonCriticalReads = 0;
  let criticalReads = 0;
  let disabledReads = 0;
  function Harness() {
    useHubQuery(["room", "alpha", "env"], async () => ++nonCriticalReads, 3_000);
    useHubQuery(["room", "alpha", "permissions"], async () => ++criticalReads, 2_000, {
      hidden: HIDDEN_CRITICAL_POLL_MS,
    });
    useHubQuery(["room", "alpha", "usage"], async () => ++disabledReads, 15_000, { enabled: false });
    return null;
  }
  const setVisibility = (next) => act(async () => {
    visibility = next;
    window.document.dispatchEvent(new window.Event("visibilitychange"));
  });

  await act(async () => root.render(createElement(QueryClientProvider, { client }, createElement(Harness))));
  assert.equal(nonCriticalReads, 1);
  assert.equal(criticalReads, 1);
  assert.equal(disabledReads, 0);

  // A visible window that loses focus keeps normal polling intervals.
  await act(async () => window.dispatchEvent(new window.Event("blur")));
  await act(async () => t.mock.timers.tick(3_000));
  assert.equal(nonCriticalReads, 2);
  assert.equal(criticalReads, 2);

  // While hidden, non-critical polls stop and critical polls run every 15 s.
  await setVisibility("hidden");
  await act(async () => t.mock.timers.tick(14_000));
  assert.equal(nonCriticalReads, 2);
  assert.equal(criticalReads, 2);

  await act(async () => t.mock.timers.tick(1_000));
  assert.equal(nonCriticalReads, 2);
  assert.equal(criticalReads, 3);

  await act(async () => t.mock.timers.tick(15_000));
  assert.equal(nonCriticalReads, 2);
  assert.equal(criticalReads, 4);

  // Becoming visible refreshes all active queries at once, while disabled queries stay idle.
  await setVisibility("visible");
  assert.equal(nonCriticalReads, 3);
  assert.equal(criticalReads, 5);
  assert.equal(disabledReads, 0);

  // Normal intervals resume after becoming visible.
  await act(async () => t.mock.timers.tick(3_000));
  assert.equal(nonCriticalReads, 4);
  assert.equal(criticalReads, 6);
});
