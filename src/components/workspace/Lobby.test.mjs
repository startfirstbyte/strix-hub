import assert from "node:assert/strict";
import { after, before, test } from "node:test";
import { notifyManager, QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { parseHTML } from "linkedom";
import { act, createElement } from "react";
import { createServer } from "vite";

const { window, document } = parseHTML("<html><body><div id='root'></div></body></html>");
document.oninput = null;
const globals = {
  window, document, IS_REACT_ACT_ENVIRONMENT: true,
  localStorage: { getItem: () => null, setItem() {}, removeItem() {} },
};
const previous = new Map();
let server, Lobby, hub, createRoot;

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
  ({ default: Lobby } = await server.ssrLoadModule("/src/components/workspace/Lobby.tsx"));
  ({ hub } = await server.ssrLoadModule("/src/lib/api.ts"));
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

const defaultsFrom = (name) => ({ from_room: { name }, providers: [] });
const text = () => document.getElementById("root").textContent;
const openButton = () => Array.from(document.querySelectorAll("button")).find((b) => b.textContent === "Open room");

async function mountLobby(t, client) {
  const root = createRoot(document.getElementById("root"));
  let mounted = true;
  const unmount = async () => {
    if (mounted) await act(async () => root.unmount());
    mounted = false;
  };
  t.after(unmount);
  await act(async () => root.render(createElement(QueryClientProvider, { client },
    createElement(Lobby, { onCreated() {} }),
  )));
  return unmount;
}

test("each project shortcut selects its folder again and keeps the provider draft", async (t) => {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  t.after(() => client.clear());
  t.mock.method(hub, "providers", async () => []);
  t.mock.method(hub, "labels", async () => []);
  t.mock.method(hub, "roomDefaults", async () => ({ from_room: null, providers: [] }));
  t.mock.method(localStorage, "getItem", () => JSON.stringify(["/work/recent", "/work/other"]));
  const root = createRoot(document.getElementById("root"));
  t.after(() => act(async () => root.unmount()));
  const open = (request) => act(async () => root.render(createElement(QueryClientProvider, { client },
    createElement(Lobby, { onCreated() {}, request }),
  )));
  const click = (element) => act(async () => element.dispatchEvent(new window.Event("click", { bubbles: true })));
  const selected = () => document.querySelector(".folder-btn .mono").textContent;
  const switchedOn = () => Array.from(document.querySelectorAll('[role="switch"], input[type="checkbox"]'),
    (control) => control.getAttribute("aria-checked") ?? String(control.checked));

  const first = { folder: "/work/shop" };
  await open(first);
  assert.equal(selected(), "/work/shop");

  const initial = switchedOn();
  await click(document.querySelector('[role="switch"], input[type="checkbox"]'));
  const draft = switchedOn();
  assert.notDeepEqual(draft, initial);
  await click(document.querySelector(".folder-btn"));
  await click(document.querySelector('[role="dialog"] [title="/work/other"]'));
  await open(first);
  assert.equal(selected(), "/work/other", "a re-render of the same navigation keeps the chosen folder");

  await open({ folder: "/work/shop" });
  assert.equal(selected(), "/work/shop");
  assert.deepEqual(switchedOn(), draft);

  await open({});
  assert.equal(selected(), "/work/shop", "New room without a project keeps the current folder");
});

test("reopening waits for fresh defaults instead of building the form from the cache", async (t) => {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  t.after(() => client.clear());
  t.mock.method(hub, "providers", async () => []);
  t.mock.method(hub, "labels", async () => []);
  const second = Promise.withResolvers();
  let reads = 0;
  t.mock.method(hub, "roomDefaults", () => (++reads === 1 ? Promise.resolve(defaultsFrom("Old room")) : second.promise));

  const unmount = await mountLobby(t, client);
  assert.match(text(), /From your last room: Old room/);
  await unmount();

  await mountLobby(t, client);
  assert.match(text(), /Loading providers and labels…/);
  assert.doesNotMatch(text(), /Old room/);
  assert.equal(openButton().disabled, true);

  await act(async () => second.resolve(defaultsFrom("New room name")));
  assert.match(text(), /From your last room: New room name/);
});

test("a failed first load offers Retry and then shows the form", async (t) => {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  t.after(() => client.clear());
  t.mock.method(hub, "providers", async () => []);
  t.mock.method(hub, "labels", async () => []);
  let reads = 0;
  t.mock.method(hub, "roomDefaults", async () => {
    if (++reads === 1) throw new Error("Hub is down");
    return defaultsFrom("Recovered");
  });

  await mountLobby(t, client);
  assert.match(text(), /Hub is down/);
  const retry = Array.from(document.querySelectorAll("button")).find((b) => b.textContent === "Retry");
  await act(async () => retry.dispatchEvent(new window.Event("click", { bubbles: true })));
  assert.doesNotMatch(text(), /Hub is down/);
  assert.match(text(), /From your last room: Recovered/);
});
