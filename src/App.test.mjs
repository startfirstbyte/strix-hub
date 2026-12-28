// Locks what Strix remembers between launches: the last room and the sidebar. Run: npm test.
import assert from "node:assert/strict";
import { after, before, beforeEach, test } from "node:test";
import { notifyManager, QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { parseHTML } from "linkedom";
import { act, createElement } from "react";
import { createServer } from "vite";

const { window, document } = parseHTML("<html><body><div id='root'></div></body></html>");
document.oninput = null;
window.matchMedia = () => ({ matches: false, addEventListener() {}, removeEventListener() {} });
Object.assign(window.HTMLElement.prototype, { scrollIntoView() {}, focus() {} });
const stored = new Map();
const globals = {
  window, document, IS_REACT_ACT_ENVIRONMENT: true,
  ResizeObserver: class { observe() {} unobserve() {} disconnect() {} },
  MutationObserver: class { observe() {} disconnect() {} takeRecords() { return []; } },
  getComputedStyle: () => ({ minWidth: "0px" }),
  localStorage: {
    getItem: (key) => stored.get(key) ?? null,
    setItem: (key, value) => stored.set(key, value),
    removeItem: (key) => stored.delete(key),
    key: (index) => [...stored.keys()][index] ?? null,
    get length() { return stored.size; },
  },
};
const previous = new Map();
let server, App, ErrorBoundary, hub, drafts, createRoot;

before(async () => {
  for (const [name, value] of Object.entries(globals)) {
    previous.set(name, Object.getOwnPropertyDescriptor(globalThis, name));
    Object.defineProperty(globalThis, name, { configurable: true, writable: true, value });
  }
  server = await createServer({
    configFile: false,
    optimizeDeps: { noDiscovery: true },
    server: { middlewareMode: true, watch: null, ws: false },
  });
  ({ default: App } = await server.ssrLoadModule("/src/App.tsx"));
  ({ default: ErrorBoundary } = await server.ssrLoadModule("/src/components/shared/ErrorBoundary.tsx"));
  ({ hub } = await server.ssrLoadModule("/src/lib/api.ts"));
  drafts = await server.ssrLoadModule("/src/components/workspace/lobby/newRoomDraft.ts");
  ({ createRoot } = await import("react-dom/client"));
  notifyManager.setScheduler(queueMicrotask);
});

after(async () => {
  notifyManager.setScheduler((callback) => setTimeout(callback, 0));
  await server?.close();
  for (const [name, descriptor] of previous) {
    if (descriptor) Object.defineProperty(globalThis, name, descriptor);
    else delete globalThis[name];
  }
});

beforeEach(() => {
  stored.clear();
  drafts.resetNewRoomDraft();
});

const listed = (code) => ({ id: 1, code, name: `Room ${code}`, folder: "/work/shop", project: "shop", project_id: 1, pinned: false, pending_permissions: 0 });
const byLabel = (label) => document.querySelector(`[aria-label="${label}"]`);
const click = (element) => act(async () => element.click());
const roomShown = () => document.querySelector('section[aria-label="Room"]') !== null;
const lobbyShown = () => document.querySelector(".lobby") !== null;

/** Mount the app against a Hub that lists `codes`. Reads it does not stub fail, which the screens allow. */
async function launch(t, codes) {
  const list = { codes };
  t.mock.method(hub, "rooms", async () => list.codes.map(listed));
  t.mock.method(hub, "room", async (code) => ({ room: listed(code), members: [] }));
  t.mock.method(hub, "providers", async () => [{ provider: "claude", path: "/bin/claude", logged_in: true, models: [] }]);
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  const root = createRoot(document.getElementById("root"));
  const quit = async () => {
    await act(async () => root.unmount());
    client.clear();
  };
  let running = true;
  t.after(() => (running ? quit() : undefined));
  await act(async () => root.render(createElement(QueryClientProvider, { client }, createElement(App))));
  return { list, client, quit: async () => { running = false; await quit(); } };
}

test("Strix starts in the room that was open last", async (t) => {
  stored.set("strix.lastRoom", "demo");
  const app = await launch(t, ["demo"]);
  assert.ok(roomShown());
  assert.equal(byLabel("Room demo").getAttribute("aria-current"), "page");

  // Only the first list is checked: a room created later can be missing from one.
  app.list.codes = [];
  await act(async () => app.client.refetchQueries({ queryKey: ["rooms"] }));
  assert.ok(roomShown());
});

test("a remembered room that no longer exists leads to the Lobby", async (t) => {
  stored.set("strix.lastRoom", "gone");
  await launch(t, ["demo"]);
  assert.ok(lobbyShown());
  assert.equal(stored.has("strix.lastRoom"), false);
});

test("a room is remembered, the Lobby forgets it, and Skills leaves it", async (t) => {
  await launch(t, ["demo"]);
  assert.ok(lobbyShown());

  await click(byLabel("Room demo"));
  assert.equal(stored.get("strix.lastRoom"), "demo");
  await click(byLabel("Skills"));
  assert.equal(stored.get("strix.lastRoom"), "demo");
  await click(byLabel("New room"));
  assert.equal(stored.has("strix.lastRoom"), false);
});

test("opening the room a failed send left behind forgets it as unopened", async (t) => {
  await launch(t, ["demo"]);
  drafts.pendingRoom.current = { room: listed("demo") };

  await click(byLabel("Room demo"));

  assert.equal(drafts.pendingRoom.current, null);
});

test("the sidebar stays collapsed after a restart", async (t) => {
  const app = await launch(t, []);
  await click(byLabel("Collapse sidebar"));
  assert.equal(stored.get("strix.sidebarOpen"), "false");
  await app.quit();

  await launch(t, []);
  assert.ok(byLabel("Expand sidebar"));
});

test("a screen that crashes is not reopened at the next launch", async (t) => {
  stored.set("strix.lastRoom", "demo");
  stored.set("strix.sidePanels.demo", '["canvas"]');
  t.mock.method(hub, "logUiError", async () => {});
  const Crash = () => { throw new Error("render failed"); };
  const root = createRoot(document.getElementById("root"), { onCaughtError() {} });
  t.after(() => act(async () => root.unmount()));

  await act(async () => root.render(createElement(ErrorBoundary, null, createElement(Crash))));

  assert.deepEqual([...stored.keys()], []);
});

/** Launch in a room with the provider catalog still being read, so asking for the Lobby has to wait. */
async function launchWithSlowCatalog(t) {
  stored.set("strix.lastRoom", "demo");
  await launch(t, ["demo"]);
  const catalog = Promise.withResolvers();
  t.mock.method(hub, "providers", () => catalog.promise);
  return () => act(async () => catalog.resolve([{ provider: "claude", path: "/bin/claude", logged_in: true, models: [] }]));
}

test("a project's New room asked for during a slow read wins over the plain one", async (t) => {
  const answer = await launchWithSlowCatalog(t);
  await click(byLabel("New room"));
  await click(byLabel("More actions for project shop"));
  await click(Array.from(document.querySelectorAll('[role="menuitem"]')).find((b) => b.textContent.includes("New room")));
  await answer();

  assert.equal(document.querySelector(".folder-chip").title, "/work/shop");
});

test("a room opened during a slow read is not replaced by the Lobby", async (t) => {
  const answer = await launchWithSlowCatalog(t);
  await click(byLabel("New room"));
  await click(byLabel("Room demo"));
  await answer();

  assert.ok(roomShown());
});
