import assert from "node:assert/strict";
import { after, before, beforeEach, test } from "node:test";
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
let server, Lobby, hub, createRoot, drafts;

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

// The New room setup outlives a mounted Lobby, so each test starts from an empty one.
beforeEach(() => drafts.resetNewRoomDraft());

const claudeCli = { provider: "claude", path: "/bin/claude", logged_in: true, models: [] };
const codexCli = { provider: "codex", path: "/bin/codex", logged_in: true, models: [] };
const labels = [{ id: 1, name: "Code", builtin: true, writes_code: true, instructions: "" }];
const team = (provider, name) => ({
  from_room: { name },
  providers: [{ provider, enabled: true, master: true, label_ids: [1], model: null, effort: null }],
});
const text = () => document.getElementById("root").textContent;
const openButton = () => document.querySelector(".setup-box .pri");
const agentsChip = () => document.querySelector('button[aria-label^="Agents:"]');
const alertText = () => document.querySelector('[role="alert"]')?.textContent ?? "";
const button = (name) => Array.from(document.querySelectorAll("button")).find((b) => b.textContent === name);
/** Only the recent folders are stored; every other key is empty. */
const recent = (...folders) => (key) => (key === "strix.recentFolders" ? JSON.stringify(folders) : null);
const newClient = (t) => {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  t.after(() => client.clear());
  return client;
};

async function mountLobby(t, client, onCreated = () => {}, onOpenConnections = () => {}, request) {
  const root = createRoot(document.getElementById("root"));
  let mounted = true;
  const unmount = async () => {
    if (mounted) await act(async () => root.unmount());
    mounted = false;
  };
  t.after(unmount);
  await act(async () => root.render(createElement(QueryClientProvider, { client },
    createElement(Lobby, { onCreated, onOpenConnections, request }),
  )));
  return unmount;
}

test("each project shortcut selects its folder again", async (t) => {
  const client = newClient(t);
  t.mock.method(hub, "providers", async () => [claudeCli]);
  t.mock.method(hub, "labels", async () => labels);
  t.mock.method(hub, "roomDefaults", async () => team("claude", "Old room"));
  t.mock.method(localStorage, "getItem", recent("/work/recent", "/work/other"));
  const root = createRoot(document.getElementById("root"));
  t.after(() => act(async () => root.unmount()));
  const open = (request) => act(async () => root.render(createElement(QueryClientProvider, { client },
    createElement(Lobby, { onCreated() {}, onOpenConnections() {}, request }),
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
  assert.equal(agentsChip().getAttribute("aria-label"), "Agents: Claude (Master)");
  await unmount();

  await mountLobby(t, client);
  assert.equal(agentsChip().getAttribute("aria-label"), "Agents: Loading agents…");
  assert.equal(agentsChip().disabled, true);
  assert.doesNotMatch(text(), /Claude/);
  assert.equal(openButton().disabled, true);

  await act(async () => second.resolve(team("codex", "New")));
  assert.equal(agentsChip().getAttribute("aria-label"), "Agents: Codex (Master)");
});

test("a failed first load offers Try again and then shows the team", async (t) => {
  const client = newClient(t);
  t.mock.method(hub, "providers", async () => [claudeCli]);
  t.mock.method(hub, "labels", async () => labels);
  let reads = 0;
  t.mock.method(hub, "roomDefaults", async () => {
    if (++reads === 1) throw new Error("Hub is down");
    return team("claude", "Recovered");
  });

  await mountLobby(t, client);
  assert.match(alertText(), /Strix could not load your agents/);
  assert.match(document.querySelector("details").textContent, /Hub is down/);
  assert.equal(openButton().disabled, true);
  await click(button("Try again"));
  assert.doesNotMatch(text(), /Hub is down/);
  assert.equal(agentsChip().getAttribute("aria-label"), "Agents: Claude (Master)");
});

test("with no connected provider the room cannot be opened", async (t) => {
  const client = newClient(t);
  t.mock.method(hub, "providers", async () => []);
  t.mock.method(hub, "labels", async () => labels);
  t.mock.method(hub, "roomDefaults", async () => team("claude", "Old"));
  let connections = 0;
  await mountLobby(t, client, undefined, () => connections++);
  assert.match(alertText(), /No agent is signed in/);
  assert.equal(openButton().disabled, true);
  await click(button("Open Connections"));
  assert.equal(connections, 1);
});

async function typeTask(value) {
  const box = document.querySelector("textarea");
  // React tracks the value itself, so set it through the prototype setter.
  Object.getOwnPropertyDescriptor(Object.getPrototypeOf(box), "value").set.call(box, value);
  await act(async () => box.dispatchEvent(new window.Event("input", { bubbles: true })));
}

test("opening a room sends the typed task as its first message", async (t) => {
  const client = newClient(t);
  t.mock.method(hub, "providers", async () => [claudeCli]);
  t.mock.method(hub, "labels", async () => labels);
  t.mock.method(hub, "roomDefaults", async () => team("claude", "Old"));
  t.mock.method(localStorage, "getItem", recent("/work/shop"));
  const created = t.mock.method(hub, "createLabelsRoom", async () => ({ code: "abcd" }));
  const said = t.mock.method(hub, "say", async () => ({}));
  const opened = [];
  await mountLobby(t, client, (room) => opened.push(room.code));

  await typeTask("add Apple Pay");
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
  t.mock.method(localStorage, "getItem", recent("/work/shop"));
  t.mock.method(hub, "createLabelsRoom", async () => ({ code: "wxyz" }));
  t.mock.method(hub, "say", async () => { throw new Error("hub hiccup"); });
  const saved = [];
  t.mock.method(localStorage, "setItem", (key, value) => saved.push([key, value]));
  const opened = [];
  await mountLobby(t, client, (room) => opened.push(room.code));

  await typeTask("add Apple Pay");
  await act(async () => openButton().dispatchEvent(new window.Event("click", { bubbles: true })));

  assert.deepEqual(opened, ["wxyz"]);
  assert.ok(saved.some(([, value]) => String(value).includes("add Apple Pay")), "the task is stored as a draft");
});

const click = (element) => act(async () => element.dispatchEvent(new window.Event("click", { bubbles: true })));
const modeTrigger = () => document.querySelector('[aria-haspopup="menu"]');
/** Pick a mode in the permission menu; Full access also needs the confirmation. */
async function chooseMode(label) {
  await click(modeTrigger());
  await click(Array.from(document.querySelectorAll('[role="menuitemradio"]')).find((b) => b.textContent.startsWith(label)));
  if (label === "Full access") await click(button("Enable Full access"));
}

function mockLobby(t) {
  t.mock.method(hub, "providers", async () => [claudeCli]);
  t.mock.method(hub, "labels", async () => labels);
  t.mock.method(hub, "roomDefaults", async () => team("claude", "Old"));
  t.mock.method(localStorage, "getItem", recent("/work/shop"));
}

test("a room opens in Auto without granting Full access", async (t) => {
  const client = newClient(t);
  mockLobby(t);
  t.mock.method(hub, "createLabelsRoom", async () => ({ code: "auto" }));
  const granted = t.mock.method(hub, "setPermissionMode", async () => ({ permission_mode: "full_access" }));
  const opened = [];
  await mountLobby(t, client, (room) => opened.push(room.code));

  assert.equal(modeTrigger().getAttribute("aria-label"), "Permission mode: Auto");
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

  await click(modeTrigger());
  await click(document.querySelectorAll('[role="menuitemradio"]')[1]);
  assert.match(text(), /Folder: \/work\/shop/);
  assert.match(text(), /Lasts until you revoke it or Strix restarts/);
  await click(button("Enable Full access"));
  await typeTask("add Apple Pay");
  await click(openButton());

  assert.deepEqual(granted.mock.calls[0].arguments, ["full", "full_access", { confirmFullAccess: true }]);
  assert.deepEqual(order, ["create", "grant", "say"]);
  assert.deepEqual(opened, ["full"]);
});

test("a failed Full access grant sends nothing until the user opens in Auto", async (t) => {
  const client = newClient(t);
  mockLobby(t);
  const order = [];
  t.mock.method(hub, "createLabelsRoom", async () => { order.push("create"); return { code: "fail" }; });
  t.mock.method(hub, "setPermissionMode", async () => { order.push("grant"); throw new Error("No eligible writer"); });
  t.mock.method(hub, "clearFullAccess", async () => { order.push("revoke"); return {}; });
  t.mock.method(hub, "say", async () => { order.push("say"); return {}; });
  const opened = [];
  await mountLobby(t, client, (room) => opened.push(room.code));

  await chooseMode("Full access");
  await typeTask("add Apple Pay");
  await click(openButton());

  assert.deepEqual(opened, []);
  assert.deepEqual(order, ["create", "grant"]);
  assert.match(alertText(), /Full access could not be turned on.*Nothing was sent\..*No eligible writer/);

  await click(button("Open in Auto"));
  assert.deepEqual(order, ["create", "grant", "revoke", "say"]);
  assert.deepEqual(opened, ["fail"]);
});

// linkedom has no FileReader; the stub returns a fixed data URL so the upload path can run.
function stubFileReader(t) {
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
}

async function pasteImage() {
  const image = new window.File(["x"], "a.png", { type: "image/png" });
  const paste = new window.Event("paste", { bubbles: true });
  paste.clipboardData = { files: [image], getData: () => "" };
  await act(async () => document.querySelector("textarea").dispatchEvent(paste));
}

test("a retry after a failed upload neither recreates the room nor grants again", async (t) => {
  stubFileReader(t);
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

  await chooseMode("Full access");
  await pasteImage();
  await click(openButton());
  assert.deepEqual(opened, [], "the failed upload keeps the Lobby open");
  await click(openButton());

  assert.equal(created.mock.callCount(), 1);
  assert.equal(granted.mock.callCount(), 1);
  assert.deepEqual(opened, ["once"]);
});

/** Open the Lobby with Full access and one image, and let the first upload fail. Returns the Hub calls in order. */
async function failFirstSend(t, overrides = {}, clis = [claudeCli]) {
  stubFileReader(t);
  const client = newClient(t);
  mockLobby(t);
  t.mock.method(hub, "providers", async () => clis);
  t.mock.method(localStorage, "getItem", recent("/work/shop", "/work/api"));
  const calls = [];
  const opened = [];
  let rooms = 0;
  let uploads = 0;
  const responses = {
    createLabelsRoom: async () => ({ code: `room${++rooms}` }),
    setPermissionMode: async () => ({ permission_mode: "full_access" }),
    clearFullAccess: async () => ({ permission_mode: "auto" }),
    deleteRoom: async () => ({}),
    uploadFile: async () => {
      if (++uploads === 1) throw new Error("upload failed");
      return { id: uploads };
    },
    say: async () => ({}),
    ...overrides,
  };
  for (const [name, respond] of Object.entries(responses)) {
    t.mock.method(hub, name, async (target) => {
      calls.push(`${name} ${target}`);
      return respond();
    });
  }
  const unmount = await mountLobby(t, client, (room) => opened.push(room.code));
  await chooseMode("Full access");
  await pasteImage();
  await click(openButton());
  assert.deepEqual(opened, [], "the failed upload keeps the Lobby open");
  calls.length = 0;
  /** Leave the Lobby and come back to it. */
  const reopen = async () => {
    await unmount();
    await mountLobby(t, client, (room) => opened.push(room.code));
  };
  return { calls, opened, reopen };
}

async function chooseFolder(path) {
  await click(document.querySelector(".folder-chip"));
  await click(document.querySelector(`[role="dialog"] [title="${path}"]`));
}

test("switching back to Auto before a retry revokes Full access before anything is sent", async (t) => {
  const { calls, opened } = await failFirstSend(t);

  await chooseMode("Auto");
  await click(openButton());

  assert.deepEqual(calls, ["clearFullAccess room1", "uploadFile room1", "say room1"]);
  assert.deepEqual(opened, ["room1"]);
});

test("a retry sends nothing while Full access cannot be revoked", async (t) => {
  let attempts = 0;
  const { calls, opened } = await failFirstSend(t, {
    clearFullAccess: async () => {
      if (++attempts === 1) throw new Error("hub hiccup");
      return { permission_mode: "auto" };
    },
  });

  await chooseMode("Auto");
  await click(openButton());

  assert.deepEqual(calls, ["clearFullAccess room1"]);
  assert.deepEqual(opened, []);
  assert.match(document.querySelector('[role="alert"]').textContent, /^Full access could not be turned offNothing was sent\./);

  await click(openButton());
  assert.deepEqual(calls.slice(1), ["clearFullAccess room1", "uploadFile room1", "say room1"]);
  assert.deepEqual(opened, ["room1"]);
});

test("a grant that failed is still revoked when the user returns to Auto", async (t) => {
  const { calls } = await failFirstSend(t, { setPermissionMode: async () => { throw new Error("timed out"); } });

  await chooseMode("Auto");
  await click(openButton());

  assert.equal(calls[0], "clearFullAccess room1");
});

test("choosing another folder before a retry replaces the room", async (t) => {
  const { calls, opened } = await failFirstSend(t);

  await chooseMode("Auto");
  await chooseFolder("/work/api");
  await click(openButton());

  assert.deepEqual(calls, ["deleteRoom room1", "createLabelsRoom /work/api", "uploadFile room2", "say room2"]);
  assert.deepEqual(opened, ["room2"]);
});

test("a room with Full access that cannot be removed stops the retry in another folder", async (t) => {
  const { calls, opened } = await failFirstSend(t, { deleteRoom: async () => { throw new Error("hub hiccup"); } });

  await chooseFolder("/work/api");
  await click(openButton());

  assert.deepEqual(calls, ["deleteRoom room1"]);
  assert.deepEqual(opened, []);
  assert.match(document.querySelector('[role="alert"]').textContent, /^The earlier room could not be removedIt may still have Full access, so nothing was sent\./);
});

test("opening without a folder asks for one and calls nothing", async (t) => {
  const client = newClient(t);
  mockLobby(t);
  t.mock.method(localStorage, "getItem", () => null);
  const created = t.mock.method(hub, "createLabelsRoom", async () => ({ code: "none" }));
  await mountLobby(t, client);

  await click(openButton());

  assert.match(alertText(), /Choose a project folder first/);
  const chip = document.querySelector(".folder-chip");
  assert.equal(chip.getAttribute("aria-invalid"), "true");
  assert.equal(chip.getAttribute("aria-describedby"), "folder-error");
  assert.equal(created.mock.callCount(), 0);
});

const agentRow = (title) =>
  Array.from(document.querySelectorAll('[role="checkbox"]')).find((b) => b.textContent.startsWith(title));
const rows = (team) => team.map((row) => [row.provider, row.master]);

function mockTwoAgents(t) {
  mockLobby(t);
  t.mock.method(hub, "providers", async () => [claudeCli, codexCli]);
}

test("ticking an agent and Make Master change the team of the new room", async (t) => {
  const client = newClient(t);
  mockTwoAgents(t);
  const created = t.mock.method(hub, "createLabelsRoom", async () => ({ code: "team" }));
  await mountLobby(t, client);

  await click(agentsChip());
  await click(agentRow("Codex"));
  await click(document.querySelector('[aria-label="Make Codex the Master"]'));
  assert.equal(agentsChip().getAttribute("aria-label"), "Agents: Codex (Master), Claude");
  await click(openButton());

  assert.deepEqual(rows(created.mock.calls[0].arguments[1]), [["claude", false], ["codex", true]]);
});

test("with every agent unticked the room is not created", async (t) => {
  const client = newClient(t);
  mockLobby(t);
  const created = t.mock.method(hub, "createLabelsRoom", async () => ({ code: "none" }));
  await mountLobby(t, client);

  await click(agentsChip());
  await click(agentRow("Claude"));
  await click(openButton());

  assert.match(alertText(), /Choose at least one agent/);
  assert.equal(agentsChip().getAttribute("aria-describedby"), "agents-error");
  assert.equal(created.mock.callCount(), 0);
  // The picker is still open: a synthetic click has no mousedown to close it.
  await click(agentRow("Claude"));
  assert.equal(document.querySelector('[role="alert"]'), null);
});

test("changing the team before a retry replaces the room", async (t) => {
  const { calls, opened } = await failFirstSend(t, {}, [claudeCli, codexCli]);

  await click(agentsChip());
  await click(agentRow("Codex"));
  await chooseMode("Auto");
  await click(openButton());

  assert.deepEqual(calls, ["deleteRoom room1", "createLabelsRoom /work/shop", "uploadFile room2", "say room2"]);
  assert.deepEqual(opened, ["room2"]);
});

test("Full access goes back to Auto when the folder changes or an agent is added", async (t) => {
  const client = newClient(t);
  mockTwoAgents(t);
  t.mock.method(localStorage, "getItem", recent("/work/shop", "/work/api"));
  await mountLobby(t, client);
  const label = () => modeTrigger().getAttribute("aria-label");
  const reset = () => /Permission is back to Auto because the folder or the agents changed/.test(text());

  await chooseMode("Full access");
  await chooseFolder("/work/shop");
  assert.equal(label(), "Permission mode: Full access", "the same folder changes nothing");
  await chooseFolder("/work/api");
  assert.equal(label(), "Permission mode: Auto");
  assert.ok(reset());

  await chooseMode("Full access");
  assert.ok(!reset());
  await click(agentsChip());
  await click(agentRow("Codex"));
  assert.equal(label(), "Permission mode: Auto");
  assert.ok(reset());
});

async function chooseFiles(...files) {
  const input = document.querySelector('input[type="file"]');
  Object.defineProperty(input, "files", { configurable: true, value: files });
  await act(async () => input.dispatchEvent(new window.Event("change", { bubbles: true })));
}

test("a failed upload can be left out, and only the uploaded files are sent", async (t) => {
  stubFileReader(t);
  const client = newClient(t);
  mockLobby(t);
  t.mock.method(hub, "createLabelsRoom", async () => ({ code: "part" }));
  const uploads = t.mock.method(hub, "uploadFile", async (_code, name) => {
    if (name === "notes.txt") throw new Error("disk full");
    return { id: 11 };
  });
  const said = t.mock.method(hub, "say", async () => ({}));
  const opened = [];
  await mountLobby(t, client, (room) => opened.push(room.code));
  assert.equal(document.querySelector('input[type="file"]').getAttribute("accept"), null);

  await chooseFiles(
    new window.File(["a"], "notes.txt", { type: "text/plain" }),
    new window.File(["b"], "spec.pdf", { type: "application/pdf" }),
  );
  await click(openButton());

  assert.match(alertText(), /"notes\.txt" could not be uploaded/);
  assert.equal(said.mock.callCount(), 0);
  assert.ok(document.querySelector('[aria-label="Retry notes.txt"]'));

  await click(button("Open without it"));
  assert.deepEqual(said.mock.calls[0].arguments, ["part", "", [11]]);
  assert.deepEqual(uploads.mock.calls.map((call) => call.arguments[1]), ["notes.txt", "spec.pdf"], "a file left out is not tried again");
  assert.deepEqual(opened, ["part"]);
});

test("a file over the size limit is not added", async (t) => {
  const client = newClient(t);
  mockLobby(t);
  await mountLobby(t, client);

  await chooseFiles({ name: "video.mp4", type: "video/mp4", size: 26 * 1024 * 1024 });

  assert.match(alertText(), /"video\.mp4" is over 25 MBIt was not added\./);
  assert.equal(document.querySelector(".attach-chip"), null);
  await click(button("Dismiss"));
  assert.equal(document.querySelector('[role="alert"]'), null);
});

test("the typed task is still there after leaving the screen", async (t) => {
  const client = newClient(t);
  mockLobby(t);
  const stored = new Map([["strix.recentFolders", JSON.stringify(["/work/shop"])]]);
  t.mock.method(localStorage, "getItem", (key) => stored.get(key) ?? null);
  t.mock.method(localStorage, "setItem", (key, value) => stored.set(key, value));
  t.mock.method(localStorage, "removeItem", (key) => stored.delete(key));
  t.mock.method(hub, "createLabelsRoom", async () => ({ code: "kept" }));
  t.mock.method(hub, "say", async () => ({}));

  const unmount = await mountLobby(t, client);
  await typeTask("add Apple Pay");
  await unmount();
  await mountLobby(t, client);
  assert.equal(document.querySelector("textarea").value, "add Apple Pay");

  await click(openButton());
  assert.equal(stored.has("strix.newRoomTask"), false, "an opened room clears the task");
});

test("recent folders with the same name show what tells them apart", async (t) => {
  const client = newClient(t);
  mockLobby(t);
  t.mock.method(localStorage, "getItem", recent("/work/client-a/web", "/work/client-b/web"));
  await mountLobby(t, client);
  const chip = document.querySelector(".folder-chip");

  assert.equal(chip.querySelector(".setup-sub").textContent, "client-a");
  await click(chip);
  const paths = Array.from(document.querySelectorAll('[role="dialog"] .prov-line-sub'), (node) => node.textContent);
  assert.deepEqual(paths, ["/work/client-a/web", "/work/client-b/web"]);
});

const worktreeSwitch = () => document.querySelector('[aria-label="New worktree"]');

test("New worktree is offered for a Git folder, off by default", async (t) => {
  const client = newClient(t);
  mockLobby(t);
  t.mock.method(hub, "folderWorktree", async () => ({ available: true }));
  const created = t.mock.method(hub, "createLabelsRoom", async () => ({ code: "tree" }));
  await mountLobby(t, client);

  assert.equal(worktreeSwitch().getAttribute("aria-checked"), "false");
  assert.match(text(), /Starts from the last commit/);
  await click(worktreeSwitch());
  await click(openButton());

  assert.equal(created.mock.calls[0].arguments[2], true);
});

test("a folder that cannot have a worktree shows no switch", async (t) => {
  const client = newClient(t);
  mockLobby(t);
  t.mock.method(hub, "folderWorktree", async () => ({ available: false }));
  const created = t.mock.method(hub, "createLabelsRoom", async () => ({ code: "plain" }));
  await mountLobby(t, client);

  assert.equal(worktreeSwitch(), null);
  await click(openButton());
  assert.equal(created.mock.calls[0].arguments[2], false);
});

test("turning the switch on or off before a retry replaces the room", async (t) => {
  t.mock.method(hub, "folderWorktree", async () => ({ available: true }));
  const { calls } = await failFirstSend(t);

  await chooseMode("Auto");
  await click(worktreeSwitch());
  await click(openButton());

  assert.deepEqual(calls.slice(0, 2), ["deleteRoom room1", "createLabelsRoom /work/shop"]);
});

test("choosing another folder turns the switch off again", async (t) => {
  const client = newClient(t);
  mockLobby(t);
  t.mock.method(localStorage, "getItem", recent("/work/shop", "/work/api"));
  t.mock.method(hub, "folderWorktree", async () => ({ available: true }));
  await mountLobby(t, client);

  await click(worktreeSwitch());
  await chooseFolder("/work/api");

  assert.equal(worktreeSwitch().getAttribute("aria-checked"), "false");
});

test("a folder another room is editing gets a hint, and the switch stays off", async (t) => {
  const client = newClient(t);
  mockLobby(t);
  t.mock.method(hub, "folderWorktree", async () => ({ available: true, busy_room: "Checkout" }));
  await mountLobby(t, client);

  assert.match(text(), /An agent is editing this folder in Checkout/);
  assert.equal(worktreeSwitch().getAttribute("aria-checked"), "false");
  await click(worktreeSwitch());
  assert.doesNotMatch(text(), /An agent is editing this folder/);
});

const chipNames = () => Array.from(document.querySelectorAll(".attach-name"), (node) => node.textContent);
const selectedFolder = () => document.querySelector(".folder-chip").title;

test("leaving the screen keeps the folder, files, team and worktree, but not Full access", async (t) => {
  const client = newClient(t);
  mockTwoAgents(t);
  t.mock.method(localStorage, "getItem", recent("/work/shop", "/work/api"));
  t.mock.method(hub, "folderWorktree", async () => ({ available: true }));
  const revoked = t.mock.method(URL, "revokeObjectURL", () => {});

  const unmount = await mountLobby(t, client);
  await chooseFolder("/work/api");
  await click(worktreeSwitch());
  await click(agentsChip());
  await click(agentRow("Codex"));
  await chooseMode("Full access");
  await pasteImage();
  await unmount();
  await mountLobby(t, client);

  assert.equal(selectedFolder(), "/work/api");
  assert.equal(worktreeSwitch().getAttribute("aria-checked"), "true");
  assert.equal(agentsChip().getAttribute("aria-label"), "Agents: Claude (Master), Codex");
  assert.deepEqual(chipNames(), ["a.png"]);
  assert.equal(revoked.mock.callCount(), 0, "the preview of a kept file stays usable");
  assert.equal(modeTrigger().getAttribute("aria-label"), "Permission mode: Auto");

  await click(document.querySelector('[aria-label="Remove a.png"]'));
  assert.equal(revoked.mock.callCount(), 1);
});

test("a project shortcut overrides the folder kept from the last visit", async (t) => {
  const client = newClient(t);
  mockLobby(t);
  t.mock.method(localStorage, "getItem", recent("/work/shop", "/work/api"));
  t.mock.method(hub, "folderWorktree", async () => ({ available: true }));

  const unmount = await mountLobby(t, client);
  await chooseFolder("/work/api");
  await click(worktreeSwitch());
  await unmount();
  await mountLobby(t, client, undefined, undefined, { folder: "/work/docs" });

  assert.equal(selectedFolder(), "/work/docs");
  assert.equal(worktreeSwitch().getAttribute("aria-checked"), "false");
});

test("an opened room leaves the next New room empty", async (t) => {
  stubFileReader(t);
  const client = newClient(t);
  mockTwoAgents(t);
  t.mock.method(localStorage, "getItem", recent("/work/shop", "/work/api"));
  t.mock.method(hub, "createLabelsRoom", async () => ({ code: "done" }));
  t.mock.method(hub, "uploadFile", async () => ({ id: 1 }));
  t.mock.method(hub, "say", async () => ({}));
  const revoked = t.mock.method(URL, "revokeObjectURL", () => {});

  const unmount = await mountLobby(t, client);
  await chooseFolder("/work/api");
  await click(agentsChip());
  await click(agentRow("Codex"));
  await pasteImage();
  await click(openButton());
  assert.equal(revoked.mock.callCount(), 1);
  await unmount();
  await mountLobby(t, client);

  assert.deepEqual(chipNames(), []);
  assert.equal(selectedFolder(), "/work/shop");
  assert.equal(agentsChip().getAttribute("aria-label"), "Agents: Claude (Master)");
});

/** Start opening a room with one image and leave the Lobby while the room is still being created. */
async function leaveWhileOpening(t) {
  stubFileReader(t);
  const client = newClient(t);
  mockLobby(t);
  t.mock.method(localStorage, "getItem", recent("/work/shop", "/work/api"));
  const creating = Promise.withResolvers();
  const created = t.mock.method(hub, "createLabelsRoom", () => creating.promise);
  const uploaded = Promise.withResolvers();
  t.mock.method(hub, "uploadFile", () => uploaded.promise);
  const opened = [];
  const onCreated = (room) => opened.push(room.code);

  const unmount = await mountLobby(t, client, onCreated);
  await pasteImage();
  await click(openButton());
  await unmount();
  await mountLobby(t, client, onCreated);
  return { created, creating, uploaded, opened };
}

test("returning while a room is opening shows it busy and creates one room", async (t) => {
  const { created, creating, uploaded, opened } = await leaveWhileOpening(t);
  t.mock.method(hub, "say", async () => ({}));

  assert.equal(openButton().textContent, "Opening…");
  assert.equal(openButton().disabled, true);
  await click(openButton());
  await pasteImage();
  assert.deepEqual(chipNames(), ["a.png"]);

  await act(async () => creating.resolve({ code: "slow" }));
  await act(async () => uploaded.resolve({ id: 3 }));
  assert.equal(created.mock.callCount(), 1);
  assert.deepEqual(opened, ["slow"]);
  assert.deepEqual(chipNames(), []);
});

test("a failure that arrives after leaving the screen is shown on return", async (t) => {
  const { creating, uploaded } = await leaveWhileOpening(t);

  await act(async () => creating.resolve({ code: "late" }));
  await act(async () => uploaded.reject(new Error("disk full")));

  assert.match(alertText(), /"a\.png" could not be uploaded/);
  assert.equal(openButton().textContent, "Open room");
  assert.ok(document.querySelector('[aria-label="Retry a.png"]'));
});

test("a room the user opened meanwhile is not deleted by a retry in another folder", async (t) => {
  const { calls, opened, reopen } = await failFirstSend(t);

  drafts.forgetPendingRoom("room1");
  await reopen();
  await chooseFolder("/work/api");
  await click(openButton());

  assert.deepEqual(calls, ["createLabelsRoom /work/api", "uploadFile room2", "say room2"]);
  assert.deepEqual(opened, ["room2"]);
});

test("a room opened before its creation returned is not deleted either", async (t) => {
  const { created, creating, uploaded } = await leaveWhileOpening(t);
  const deleted = t.mock.method(hub, "deleteRoom", async () => ({}));

  drafts.forgetPendingRoom("seen");
  await act(async () => creating.resolve({ code: "seen" }));
  await act(async () => uploaded.reject(new Error("disk full")));
  await chooseFolder("/work/api");
  await click(openButton());

  assert.equal(deleted.mock.callCount(), 0);
  assert.equal(created.mock.callCount(), 2);
});

test("deleting the project of the unopened room forgets that room", async (t) => {
  const { calls } = await failFirstSend(t, { createLabelsRoom: async () => ({ code: "gone", project_id: 4 }) });

  drafts.forgetPendingProjectRoom(4);
  await click(openButton());

  assert.equal(calls[0], "createLabelsRoom /work/shop");
});

test("after leaving the screen a failed Full access grant offers only Auto", async (t) => {
  const { reopen } = await failFirstSend(t, { setPermissionMode: async () => { throw new Error("timed out"); } });

  await reopen();

  assert.match(alertText(), /Full access could not be turned on/);
  assert.equal(button("Try again"), undefined);
  assert.ok(button("Open in Auto"));
});

test("opening a room with Full access in another folder reports no permission reset", async (t) => {
  const client = newClient(t);
  mockLobby(t);
  t.mock.method(localStorage, "getItem", recent("/work/shop", "/work/api"));
  t.mock.method(hub, "createLabelsRoom", async () => ({ code: "full" }));
  t.mock.method(hub, "setPermissionMode", async () => ({ permission_mode: "full_access" }));
  const opened = [];
  await mountLobby(t, client, (room) => opened.push(room.code));

  await chooseFolder("/work/api");
  await chooseMode("Full access");
  await click(openButton());

  assert.deepEqual(opened, ["full"]);
  assert.doesNotMatch(text(), /Permission is back to Auto/);
});

test("several files over the size limit are reported together", async (t) => {
  const client = newClient(t);
  mockLobby(t);
  await mountLobby(t, client);
  const large = (name) => ({ name, type: "video/mp4", size: 26 * 1024 * 1024 });

  await chooseFiles(large(""));
  assert.match(alertText(), /"file" is over 25 MBIt was not added\./);
  await chooseFiles(large("a.mp4"), large("b.mp4"));

  assert.match(alertText(), /2 files are over 25 MBThey were not added\./);
  assert.equal(document.querySelector('[role="alert"]').className, "notice err");
  assert.equal(document.querySelector(".attach-chip"), null);
});

test("several failed uploads are counted, and leaving all of them out sends nothing", async (t) => {
  stubFileReader(t);
  const client = newClient(t);
  mockLobby(t);
  t.mock.method(hub, "createLabelsRoom", async () => ({ code: "bare" }));
  t.mock.method(hub, "uploadFile", async () => { throw new Error("disk full"); });
  const said = t.mock.method(hub, "say", async () => ({}));
  const opened = [];
  await mountLobby(t, client, (room) => opened.push(room.code));

  await chooseFiles(
    new window.File(["a"], "notes.txt", { type: "text/plain" }),
    new window.File(["b"], "spec.pdf", { type: "application/pdf" }),
  );
  await click(openButton());
  assert.match(alertText(), /^2 files could not be uploadedNothing was sent\./);
  await click(button("Open without them"));

  assert.equal(said.mock.callCount(), 0);
  assert.deepEqual(opened, ["bare"]);
});

async function keydown(element, key, fields = {}) {
  const event = new window.Event("keydown", { bubbles: true, cancelable: true });
  Object.assign(event, { key, ...fields });
  await act(async () => element.dispatchEvent(event));
  return event;
}

test("Enter opens a room only for a task or a file; Shift+Enter and composing are left alone", async (t) => {
  stubFileReader(t);
  const client = newClient(t);
  mockLobby(t);
  const created = t.mock.method(hub, "createLabelsRoom", async () => ({ code: "keys" }));
  t.mock.method(hub, "uploadFile", async () => ({ id: 1 }));
  t.mock.method(hub, "say", async () => ({}));
  const opened = [];
  await mountLobby(t, client, (room) => opened.push(room.code));
  const box = () => document.querySelector("textarea");

  await typeTask("   ");
  assert.equal((await keydown(box(), "Enter")).defaultPrevented, true);
  assert.equal((await keydown(box(), "Enter", { shiftKey: true })).defaultPrevented, false);
  await typeTask("add Apple Pay");
  assert.equal((await keydown(box(), "Enter", { shiftKey: true })).defaultPrevented, false);
  assert.equal((await keydown(box(), "Enter", { isComposing: true })).defaultPrevented, false);
  assert.equal((await keydown(box(), "a")).defaultPrevented, false);
  assert.equal(created.mock.callCount(), 0);

  await typeTask("");
  await pasteImage();
  await keydown(box(), "Enter");

  assert.equal(created.mock.callCount(), 1);
  assert.deepEqual(opened, ["keys"]);
});

test("nothing is opened while the team is loading or nobody is signed in", async (t) => {
  const client = newClient(t);
  mockLobby(t);
  const answer = Promise.withResolvers();
  t.mock.method(hub, "roomDefaults", () => answer.promise);
  t.mock.method(hub, "providers", async () => []);
  const created = t.mock.method(hub, "createLabelsRoom", async () => ({ code: "no" }));
  await mountLobby(t, client);
  await typeTask("add Apple Pay");

  await keydown(document.querySelector("textarea"), "Enter");
  assert.equal(document.querySelector('[role="alert"]'), null);
  await act(async () => answer.resolve(team("claude", "Old")));
  await keydown(document.querySelector("textarea"), "Enter");

  assert.equal(created.mock.callCount(), 0);
  assert.equal(document.querySelector('[role="alert"]').className, "notice");
  assert.equal(document.querySelectorAll('[role="alert"]').length, 1);
});

test("a missing folder focuses the folder chip, and choosing one clears the message", async (t) => {
  const client = newClient(t);
  mockLobby(t);
  let folders = [];
  t.mock.method(localStorage, "getItem", (key) => recent(...folders)(key));
  const focused = [];
  window.HTMLElement.prototype.focus = function focus() { focused.push(this); };
  t.after(() => delete window.HTMLElement.prototype.focus);
  await mountLobby(t, client);

  await click(openButton());
  assert.equal(focused.at(-1), document.querySelector(".folder-chip"));
  folders = ["/work/shop"];
  await chooseFolder("/work/shop");

  assert.equal(document.querySelector('[role="alert"]'), null);
  assert.equal(document.querySelector(".folder-chip").getAttribute("aria-invalid"), null);
  assert.equal(document.querySelector(".folder-chip").getAttribute("aria-describedby"), null);
});

test("Full access is kept when a writer leaves the team, and not when it joins again", async (t) => {
  const client = newClient(t);
  mockTwoAgents(t);
  await mountLobby(t, client);
  const label = () => modeTrigger().getAttribute("aria-label");
  const writers = async () => {
    await click(modeTrigger());
    const names = document.querySelector(".permission-mode-status.is-active").textContent;
    await click(modeTrigger());
    return names;
  };

  await click(agentsChip());
  await click(agentRow("Codex"));
  await chooseMode("Full access");
  assert.equal(await writers(), "Starts for Claude, Codex when the room opens.");

  // The picker stays open: a synthetic click has no mousedown to close it.
  await click(agentRow("Codex"));
  assert.equal(label(), "Permission mode: Full access");
  assert.equal(await writers(), "Starts for Claude when the room opens.");
  assert.doesNotMatch(text(), /Permission is back to Auto/);

  await click(agentRow("Codex"));
  assert.equal(label(), "Permission mode: Auto");
  assert.match(document.querySelector('[role="status"].small').textContent, /Permission is back to Auto/);
});

test("a room or a task that fails is named and can be tried again", async (t) => {
  stubFileReader(t);
  const client = newClient(t);
  mockLobby(t);
  let failCreate = true;
  let failSay = true;
  const created = t.mock.method(hub, "createLabelsRoom", async () => {
    if (failCreate) throw new Error("Hub offline");
    return { code: "again" };
  });
  const uploads = t.mock.method(hub, "uploadFile", async () => ({ id: 5 }));
  t.mock.method(hub, "say", async () => {
    if (failSay) throw new Error("say refused");
    return {};
  });
  const opened = [];
  await mountLobby(t, client, (room) => opened.push(room.code));
  await pasteImage();

  await click(openButton());
  assert.equal(alertText(), "The room could not be createdError: Hub offlineTry again");
  failCreate = false;
  await click(button("Try again"));
  assert.equal(alertText(), "The task could not be sentError: say refusedTry again");
  assert.deepEqual(opened, []);
  failSay = false;
  await click(button("Try again"));

  assert.equal(created.mock.callCount(), 2);
  assert.equal(uploads.mock.callCount(), 1);
  assert.deepEqual(opened, ["again"]);
});

test("an empty room in Auto that cannot be removed does not stop a retry in another folder", async (t) => {
  stubFileReader(t);
  const client = newClient(t);
  mockLobby(t);
  t.mock.method(localStorage, "getItem", recent("/work/shop", "/work/api"));
  let rooms = 0;
  t.mock.method(hub, "createLabelsRoom", async () => ({ code: `room${++rooms}` }));
  const deleted = t.mock.method(hub, "deleteRoom", async () => { throw new Error("hub hiccup"); });
  let uploads = 0;
  t.mock.method(hub, "uploadFile", async () => {
    if (++uploads === 1) throw new Error("upload failed");
    return { id: uploads };
  });
  t.mock.method(hub, "say", async () => ({}));
  const opened = [];
  await mountLobby(t, client, (room) => opened.push(room.code));
  await pasteImage();
  await click(openButton());

  await chooseFolder("/work/api");
  await click(openButton());

  assert.equal(deleted.mock.callCount(), 1);
  assert.deepEqual(opened, ["room2"]);
});

test("a wanted worktree is kept while the Hub has not answered about the folder", async (t) => {
  const client = newClient(t);
  mockLobby(t);
  t.mock.method(hub, "folderWorktree", () => new Promise(() => {}));
  const created = t.mock.method(hub, "createLabelsRoom", async () => ({ code: "wait" }));
  drafts.updateNewRoomDraft({ worktree: true });
  await mountLobby(t, client);

  await click(openButton());

  assert.equal(created.mock.calls[0].arguments[2], true);
});

test("dragging files over the screen shows where to drop them, and the drop attaches them", async (t) => {
  const client = newClient(t);
  mockLobby(t);
  await mountLobby(t, client);
  const drag = async (type) => {
    const event = new window.Event(type, { bubbles: true, cancelable: true });
    event.dataTransfer = { types: ["Files"], files: [new window.File(["a"], "notes.txt", { type: "text/plain" })] };
    await act(async () => document.querySelector("section.lobby").dispatchEvent(event));
  };

  await drag("dragenter");
  const overlay = document.querySelector("section.lobby > .drop-overlay");
  assert.equal(overlay.getAttribute("aria-hidden"), "true");
  assert.equal(overlay.textContent, "Drop files or images here to attach");
  await drag("drop");

  assert.equal(document.querySelector(".drop-overlay"), null);
  assert.deepEqual(chipNames(), ["notes.txt"]);
});

async function chooseGeneral() {
  await click(document.querySelector(".folder-chip"));
  const option = Array.from(document.querySelectorAll('[role="dialog"] button'))
    .find((node) => node.textContent.includes("General chat (no folder)"));
  await click(option);
}

test("lobby_general_selection_never_falls_back_to_recent_folder", async (t) => {
  const client = newClient(t);
  t.mock.method(hub, "providers", async () => [claudeCli, codexCli]);
  t.mock.method(hub, "labels", async () => labels);
  const defaultScopes = [];
  t.mock.method(hub, "roomDefaults", async (scope = "project") => {
    defaultScopes.push(scope);
    return scope === "general" ? team("codex", "General chat") : team("claude", "Shop");
  });
  const worktreePolls = t.mock.method(hub, "folderWorktree", async () => ({ available: true }));
  const created = t.mock.method(hub, "createLabelsRoom", async () => ({ code: "gen1", general: true }));
  const savedKeys = [];
  t.mock.method(localStorage, "getItem", recent("/work/shop", "/work/api"));
  t.mock.method(localStorage, "setItem", (key, value) => savedKeys.push([key, value]));
  const opened = [];

  const unmount = await mountLobby(t, client, (room) => opened.push(room.code));
  assert.equal(selectedFolder(), "/work/shop");
  const pollsBeforeGeneral = worktreePolls.mock.callCount();

  await chooseGeneral();
  assert.equal(document.querySelector(".folder-chip").textContent, "General");
  assert.equal(document.querySelector(".folder-chip").title, "General chat (no folder)");
  assert.equal(worktreeSwitch(), null);
  assert.equal(worktreePolls.mock.callCount(), pollsBeforeGeneral);
  assert.equal(agentsChip().getAttribute("aria-label"), "Agents: Codex (Master)");
  assert.deepEqual(defaultScopes, ["project", "general"]);

  await click(openButton());
  assert.deepEqual(created.mock.calls[0].arguments[0], null);
  assert.equal(created.mock.calls[0].arguments[2], false);
  assert.deepEqual(opened, ["gen1"]);
  assert.equal(savedKeys.some(([key]) => key === "strix.recentFolders"), false);

  await unmount();
  // Sidebar shortcut { general: true } selects General over recentFolders()[0].
  await mountLobby(t, client, undefined, undefined, { general: true });
  assert.equal(document.querySelector(".folder-chip").textContent, "General");
  assert.equal(worktreeSwitch(), null);
});

test("lobby_switch_between_general_and_folder_discards_pending_room", async (t) => {
  stubFileReader(t);
  const client = newClient(t);
  t.mock.method(hub, "providers", async () => [claudeCli]);
  t.mock.method(hub, "labels", async () => labels);
  t.mock.method(hub, "roomDefaults", async () => team("claude", "Old"));
  t.mock.method(localStorage, "getItem", recent("/work/shop", "/work/api"));
  const calls = [];
  const opened = [];
  let rooms = 0;
  let uploads = 0;
  t.mock.method(hub, "createLabelsRoom", async (folder) => {
    calls.push(`createLabelsRoom ${folder === null ? "null" : folder}`);
    return { code: `room${++rooms}`, general: folder === null };
  });
  t.mock.method(hub, "deleteRoom", async (code) => {
    calls.push(`deleteRoom ${code}`);
    return {};
  });
  t.mock.method(hub, "uploadFile", async (code) => {
    calls.push(`uploadFile ${code}`);
    if (++uploads === 1) throw new Error("upload failed");
    return { id: uploads };
  });
  t.mock.method(hub, "say", async (code) => {
    calls.push(`say ${code}`);
    return {};
  });

  await mountLobby(t, client, (room) => opened.push(room.code), undefined, { general: true });
  await pasteImage();
  await click(openButton());
  assert.deepEqual(opened, []);
  assert.deepEqual(calls, ["createLabelsRoom null", "uploadFile room1"]);

  calls.length = 0;
  await chooseFolder("/work/api");
  await click(openButton());
  assert.deepEqual(calls, ["deleteRoom room1", "createLabelsRoom /work/api", "uploadFile room2", "say room2"]);
  assert.deepEqual(opened, ["room2"]);
});

test("lobby_general_full_access_confirmation_resets_on_target_change", async (t) => {
  const client = newClient(t);
  mockLobby(t);
  t.mock.method(localStorage, "getItem", recent("/work/shop", "/work/api"));
  await mountLobby(t, client, undefined, undefined, { general: true });
  const label = () => modeTrigger().getAttribute("aria-label");
  const resetNotice = () => /Permission is back to Auto/.test(text());

  await click(modeTrigger());
  await click(document.querySelectorAll('[role="menuitemradio"]')[1]);
  assert.match(text(), /Room: General chat/);
  assert.doesNotMatch(text(), /Folder:/);
  assert.match(text(), /Writers can reach files anywhere on this computer/);
  await click(button("Enable Full access"));
  assert.equal(label(), "Permission mode: Full access");

  // Switching from General to a folder drops confirmation and shows the reset notice.
  await chooseFolder("/work/api");
  assert.equal(label(), "Permission mode: Auto");
  assert.ok(resetNotice());

  // Switching from a folder to General also drops confirmation and shows the reset notice.
  await chooseMode("Full access");
  assert.equal(label(), "Permission mode: Full access");
  await chooseGeneral();
  assert.equal(label(), "Permission mode: Auto");
  assert.ok(resetNotice());
});
