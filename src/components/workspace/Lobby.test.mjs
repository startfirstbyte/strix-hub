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

const claudeCli = { provider: "claude", path: "/bin/claude", logged_in: true, models: [] };
const codexCli = { provider: "codex", path: "/bin/codex", logged_in: true, models: [] };
const labels = [{ id: 1, name: "Code", builtin: true, writes_code: true, instructions: "" }];
const team = (provider, name) => ({
  from_room: { name },
  providers: [{ provider, enabled: true, master: true, label_ids: [1], model: null, effort: null }],
});
const text = () => document.getElementById("root").textContent;
const openButton = () => document.querySelector('button[aria-label="Open room"]');
const newClient = (t) => {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  t.after(() => client.clear());
  return client;
};

async function mountLobby(t, client, onCreated = () => {}) {
  const root = createRoot(document.getElementById("root"));
  let mounted = true;
  const unmount = async () => {
    if (mounted) await act(async () => root.unmount());
    mounted = false;
  };
  t.after(unmount);
  await act(async () => root.render(createElement(QueryClientProvider, { client },
    createElement(Lobby, { onCreated }),
  )));
  return unmount;
}

test("each project shortcut selects its folder again", async (t) => {
  const client = newClient(t);
  t.mock.method(hub, "providers", async () => [claudeCli]);
  t.mock.method(hub, "labels", async () => labels);
  t.mock.method(hub, "roomDefaults", async () => team("claude", "Old room"));
  t.mock.method(localStorage, "getItem", () => JSON.stringify(["/work/recent", "/work/other"]));
  const root = createRoot(document.getElementById("root"));
  t.after(() => act(async () => root.unmount()));
  const open = (request) => act(async () => root.render(createElement(QueryClientProvider, { client },
    createElement(Lobby, { onCreated() {}, request }),
  )));
  const click = (element) => act(async () => element.dispatchEvent(new window.Event("click", { bubbles: true })));
  const selected = () => document.querySelector(".folder-chip").title;

  const first = { folder: "/work/shop" };
  await open(first);
  assert.equal(selected(), "/work/shop");
  await click(document.querySelector(".folder-chip"));
  await click(document.querySelector('[role="dialog"] [title="/work/other"]'));
  await open(first);
  assert.equal(selected(), "/work/other", "a re-render of the same navigation keeps the chosen folder");

  await open({ folder: "/work/shop" });
  assert.equal(selected(), "/work/shop");
  await open({});
  assert.equal(selected(), "/work/shop", "New room without a project keeps the current folder");
});

test("reopening waits for the fresh team instead of using the cache", async (t) => {
  const client = newClient(t);
  t.mock.method(hub, "providers", async () => [claudeCli, codexCli]);
  t.mock.method(hub, "labels", async () => labels);
  const second = Promise.withResolvers();
  let reads = 0;
  t.mock.method(hub, "roomDefaults", () => (++reads === 1 ? Promise.resolve(team("claude", "Old")) : second.promise));

  const unmount = await mountLobby(t, client);
  assert.match(text(), /With Claude/);
  await unmount();

  await mountLobby(t, client);
  assert.match(text(), /Loading…/);
  assert.doesNotMatch(text(), /With Claude/);
  assert.equal(openButton().disabled, true);

  await act(async () => second.resolve(team("codex", "New")));
  assert.match(text(), /With Codex/);
});

test("a failed first load offers Retry and then shows the team", async (t) => {
  const client = newClient(t);
  t.mock.method(hub, "providers", async () => [claudeCli]);
  t.mock.method(hub, "labels", async () => labels);
  let reads = 0;
  t.mock.method(hub, "roomDefaults", async () => {
    if (++reads === 1) throw new Error("Hub is down");
    return team("claude", "Recovered");
  });

  await mountLobby(t, client);
  assert.match(text(), /Hub is down/);
  const retry = Array.from(document.querySelectorAll("button")).find((b) => b.textContent === "Retry");
  await act(async () => retry.dispatchEvent(new window.Event("click", { bubbles: true })));
  assert.doesNotMatch(text(), /Hub is down/);
  assert.match(text(), /With Claude/);
});

test("with no connected provider the room cannot be opened", async (t) => {
  const client = newClient(t);
  t.mock.method(hub, "providers", async () => []);
  t.mock.method(hub, "labels", async () => labels);
  t.mock.method(hub, "roomDefaults", async () => team("claude", "Old"));
  await mountLobby(t, client);
  assert.match(text(), /No provider is connected/);
  assert.equal(openButton().disabled, true);
});

test("opening a room sends the typed task as its first message", async (t) => {
  const client = newClient(t);
  t.mock.method(hub, "providers", async () => [claudeCli]);
  t.mock.method(hub, "labels", async () => labels);
  t.mock.method(hub, "roomDefaults", async () => team("claude", "Old"));
  t.mock.method(localStorage, "getItem", () => JSON.stringify(["/work/shop"]));
  const created = t.mock.method(hub, "createLabelsRoom", async () => ({ code: "abcd" }));
  const said = t.mock.method(hub, "say", async () => ({}));
  const opened = [];
  await mountLobby(t, client, (room) => opened.push(room.code));

  const box = document.querySelector("textarea");
  // React tracks the value itself, so set it through the prototype setter.
  Object.getOwnPropertyDescriptor(Object.getPrototypeOf(box), "value").set.call(box, "add Apple Pay");
  await act(async () => box.dispatchEvent(new window.Event("input", { bubbles: true })));
  await act(async () => openButton().dispatchEvent(new window.Event("click", { bubbles: true })));

  assert.equal(created.mock.calls[0].arguments[0], "/work/shop");
  assert.equal(created.mock.calls[0].arguments[1][0].provider, "claude");
  assert.deepEqual(said.mock.calls[0].arguments, ["abcd", "add Apple Pay"]);
  assert.deepEqual(opened, ["abcd"]);
});

test("a task that fails to send is kept as a draft in the new room", async (t) => {
  const client = newClient(t);
  t.mock.method(hub, "providers", async () => [claudeCli]);
  t.mock.method(hub, "labels", async () => labels);
  t.mock.method(hub, "roomDefaults", async () => team("claude", "Old"));
  t.mock.method(localStorage, "getItem", () => JSON.stringify(["/work/shop"]));
  t.mock.method(hub, "createLabelsRoom", async () => ({ code: "wxyz" }));
  t.mock.method(hub, "say", async () => { throw new Error("hub hiccup"); });
  const saved = [];
  t.mock.method(localStorage, "setItem", (key, value) => saved.push([key, value]));
  const opened = [];
  await mountLobby(t, client, (room) => opened.push(room.code));

  const box = document.querySelector("textarea");
  Object.getOwnPropertyDescriptor(Object.getPrototypeOf(box), "value").set.call(box, "add Apple Pay");
  await act(async () => box.dispatchEvent(new window.Event("input", { bubbles: true })));
  await act(async () => openButton().dispatchEvent(new window.Event("click", { bubbles: true })));

  assert.deepEqual(opened, ["wxyz"]);
  assert.ok(saved.some(([, value]) => String(value).includes("add Apple Pay")), "the task is stored as a draft");
});

const click = (element) => act(async () => element.dispatchEvent(new window.Event("click", { bubbles: true })));
const modeButton = (label) =>
  Array.from(document.querySelectorAll('[role="radiogroup"] [role="radio"]')).find((b) => b.textContent === label);

function mockLobby(t) {
  t.mock.method(hub, "providers", async () => [claudeCli]);
  t.mock.method(hub, "labels", async () => labels);
  t.mock.method(hub, "roomDefaults", async () => team("claude", "Old"));
  t.mock.method(localStorage, "getItem", () => JSON.stringify(["/work/shop"]));
}

test("a room opens in Auto without granting Full access", async (t) => {
  const client = newClient(t);
  mockLobby(t);
  t.mock.method(hub, "createLabelsRoom", async () => ({ code: "auto" }));
  const granted = t.mock.method(hub, "setPermissionMode", async () => ({ permission_mode: "full_access" }));
  const opened = [];
  await mountLobby(t, client, (room) => opened.push(room.code));

  assert.equal(modeButton("Auto").getAttribute("aria-checked"), "true");
  await click(openButton());

  assert.equal(granted.mock.callCount(), 0);
  assert.deepEqual(opened, ["auto"]);
});

test("choosing Full access grants it before the task is sent", async (t) => {
  const client = newClient(t);
  mockLobby(t);
  const order = [];
  t.mock.method(hub, "createLabelsRoom", async () => { order.push("create"); return { code: "full" }; });
  const granted = t.mock.method(hub, "setPermissionMode", async () => { order.push("grant"); return { permission_mode: "full_access" }; });
  t.mock.method(hub, "say", async () => { order.push("say"); return {}; });
  const opened = [];
  await mountLobby(t, client, (room) => opened.push(room.code));

  await click(modeButton("Full access"));
  assert.match(document.getElementById("root").textContent, /lasts until you revoke it or Strix restarts/);
  const box = document.querySelector("textarea");
  Object.getOwnPropertyDescriptor(Object.getPrototypeOf(box), "value").set.call(box, "add Apple Pay");
  await act(async () => box.dispatchEvent(new window.Event("input", { bubbles: true })));
  await click(openButton());

  assert.deepEqual(granted.mock.calls[0].arguments, ["full", "full_access", { confirmFullAccess: true }]);
  assert.deepEqual(order, ["create", "grant", "say"]);
  assert.deepEqual(opened, ["full"]);
});

test("a failed Full access grant still opens the room", async (t) => {
  const client = newClient(t);
  mockLobby(t);
  t.mock.method(hub, "createLabelsRoom", async () => ({ code: "fail" }));
  t.mock.method(hub, "setPermissionMode", async () => { throw new Error("No eligible writer"); });
  const opened = [];
  await mountLobby(t, client, (room) => opened.push(room.code));

  await click(modeButton("Full access"));
  await click(openButton());

  assert.deepEqual(opened, ["fail"]);
});

test("a retry after a failed upload neither recreates the room nor grants again", async (t) => {
  // linkedom has no FileReader; the stub returns a fixed data URL so the upload path can run.
  class FileReaderStub {
    readAsDataURL() {
      queueMicrotask(() => {
        this.result = "data:image/png;base64,eA==";
        this.onload?.();
      });
    }
  }
  const hadReader = Object.getOwnPropertyDescriptor(globalThis, "FileReader");
  Object.defineProperty(globalThis, "FileReader", { configurable: true, writable: true, value: FileReaderStub });
  t.after(() => {
    if (hadReader) Object.defineProperty(globalThis, "FileReader", hadReader);
    else delete globalThis.FileReader;
  });
  const client = newClient(t);
  mockLobby(t);
  const created = t.mock.method(hub, "createLabelsRoom", async () => ({ code: "once" }));
  const granted = t.mock.method(hub, "setPermissionMode", async () => ({ permission_mode: "full_access" }));
  let uploads = 0;
  t.mock.method(hub, "uploadFile", async () => {
    if (++uploads === 1) throw new Error("upload failed");
    return { id: 7 };
  });
  t.mock.method(hub, "say", async () => ({}));
  const opened = [];
  await mountLobby(t, client, (room) => opened.push(room.code));

  await click(modeButton("Full access"));
  const box = document.querySelector("textarea");
  const image = new window.File(["x"], "a.png", { type: "image/png" });
  const paste = new window.Event("paste", { bubbles: true });
  paste.clipboardData = { files: [image], getData: () => "" };
  await act(async () => box.dispatchEvent(paste));
  await click(openButton());
  assert.deepEqual(opened, [], "the failed upload keeps the Lobby open");
  await click(openButton());

  assert.equal(created.mock.callCount(), 1);
  assert.equal(granted.mock.callCount(), 1);
  assert.deepEqual(opened, ["once"]);
});
