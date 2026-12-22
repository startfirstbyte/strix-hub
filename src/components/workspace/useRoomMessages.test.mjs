import assert from "node:assert/strict";
import { registerHooks } from "node:module";
import { test } from "node:test";
import { parseHTML } from "linkedom";
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { hub } from "../../lib/api.ts";

test("polls room messages from the cached cursor and isolates responses by room", async (t) => {
  const { window } = parseHTML("<html><body><div id='root'></div></body></html>");
  const previousWindow = globalThis.window;
  const previousActEnvironment = globalThis.IS_REACT_ACT_ENVIRONMENT;
  globalThis.window = window;
  globalThis.IS_REACT_ACT_ENVIRONMENT = true;
  t.mock.timers.enable({ apis: ["setInterval"] });

  const hookUrl = new URL("./useRoomMessages.ts", import.meta.url).href;
  const resolver = registerHooks({
    resolve(specifier, context, nextResolve) {
      const isLocalImport = context.parentURL === hookUrl && specifier.startsWith("../../");
      return nextResolve(isLocalImport ? `${specifier}.ts` : specifier, context);
    },
  });
  const { useRoomMessages } = await import(hookUrl).finally(() => resolver.deregister());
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

  const reads = [];
  t.mock.method(hub, "messages", (code, after) => {
    const read = Promise.withResolvers();
    reads.push({ code, after, ...read });
    return read.promise;
  });
  let feed;
  function Harness({ code }) {
    feed = useRoomMessages(code);
    return null;
  }
  const render = (code) => act(async () => root.render(createElement(QueryClientProvider, { client },
    createElement(Harness, { code }),
  )));
  const poll = () => act(async () => t.mock.timers.tick(2000));
  const resolve = (index, ...ids) => act(async () => reads[index].resolve(ids.map((id) => ({ id }))));
  const readArgs = () => reads.map(({ code, after }) => [code, after]);
  const messageIds = () => feed.messages.map(({ id }) => id);

  await render("alpha");
  await poll();
  assert.deepEqual(readArgs(), [["alpha", 0]]);

  await resolve(0, 3, 1, 3);
  assert.deepEqual(messageIds(), [1, 3]);
  await poll();
  assert.deepEqual(readArgs().at(-1), ["alpha", 3]);
  await poll();
  assert.equal(reads.length, 2);

  await render("beta");
  assert.deepEqual(messageIds(), []);
  assert.deepEqual(readArgs().at(-1), ["beta", 0]);
  await resolve(1, 2, 3, 4);
  assert.deepEqual(messageIds(), []);
  await resolve(2, 8);
  assert.deepEqual(messageIds(), [8]);

  await render("alpha");
  assert.deepEqual(messageIds(), [1, 3, 4]);
  assert.deepEqual(readArgs().at(-1), ["alpha", 4]);
  await act(async () => reads[3].reject(new Error("Temporary failure")));
  assert.equal(feed.error, "Error: Temporary failure");
  assert.deepEqual(messageIds(), [1, 3, 4]);
  await poll();
  assert.deepEqual(readArgs().at(-1), ["alpha", 4]);
  await resolve(4);
  assert.equal(feed.error, null);
});

test("slows room message polling to 15 s while hidden and refreshes immediately when visible again", async (t) => {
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

  const hookUrl = new URL("./useRoomMessages.ts", import.meta.url).href;
  const resolver = registerHooks({
    resolve(specifier, context, nextResolve) {
      const isLocalImport = context.parentURL === hookUrl && specifier.startsWith("../../");
      return nextResolve(isLocalImport ? `${specifier}.ts` : specifier, context);
    },
  });
  const { useRoomMessages } = await import(hookUrl).finally(() => resolver.deregister());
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

  const reads = [];
  t.mock.method(hub, "messages", (code, after) => {
    const read = Promise.withResolvers();
    reads.push({ code, after, ...read });
    return read.promise;
  });
  function Harness() {
    useRoomMessages("alpha");
    return null;
  }
  const setVisibility = (next) => act(async () => {
    visibility = next;
    window.document.dispatchEvent(new window.Event("visibilitychange"));
  });

  await act(async () => root.render(createElement(QueryClientProvider, { client }, createElement(Harness))));
  assert.equal(reads.length, 1);
  await act(async () => reads[0].resolve([{ id: 1 }]));

  await setVisibility("hidden");
  await act(async () => t.mock.timers.tick(14_000));
  assert.equal(reads.length, 1);

  await act(async () => t.mock.timers.tick(1_000));
  assert.equal(reads.length, 2);
  await act(async () => reads[1].resolve([{ id: 2 }]));

  await act(async () => t.mock.timers.tick(5_000));
  assert.equal(reads.length, 2);

  // Becoming visible refreshes at once without waiting for the next timer tick.
  await setVisibility("visible");
  assert.equal(reads.length, 3);
  await act(async () => reads[2].resolve([{ id: 3 }]));

  await act(async () => t.mock.timers.tick(2_000));
  assert.equal(reads.length, 4);
  await act(async () => reads[3].resolve([]));
});
