import assert from "node:assert/strict";
import { after, before, test } from "node:test";
import { notifyManager, QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { parseHTML } from "linkedom";
import { marked } from "marked";
import { act, createElement } from "react";
import { createServer } from "vite";

// Chat is TSX, so it is loaded through Vite (as in Room.test.mjs) rather than with registerHooks.
const { window, document } = parseHTML("<html><body><div id='root'></div></body></html>");
document.oninput = null;
window.HTMLElement.prototype.scrollIntoView = () => {};
// linkedom has no layout. The virtualized timeline needs a viewport and row heights to mount rows.
const VIEWPORT_HEIGHT = 800;
const ROW_HEIGHT = 40;
let viewportHeight = VIEWPORT_HEIGHT;
Object.defineProperties(window.HTMLElement.prototype, {
  offsetHeight: { configurable: true, get: () => ROW_HEIGHT },
  offsetWidth: { configurable: true, get: () => 600 },
  clientWidth: { configurable: true, get: () => 600 },
  // Tests that drive scrolling overwrite this on the scroller.
  clientHeight: {
    configurable: true,
    get() { return viewportHeight; },
    set(value) { Object.defineProperty(this, "clientHeight", { configurable: true, writable: true, value }); },
  },
});
const stored = new Map();
const globals = {
  window, document, IS_REACT_ACT_ENVIRONMENT: true,
  ResizeObserver: class { observe() {} unobserve() {} disconnect() {} },
  localStorage: {
    getItem: (key) => stored.get(key) ?? null,
    setItem: (key, value) => { stored.set(key, value); },
    removeItem: (key) => { stored.delete(key); },
  },
};
const previous = new Map();
let server, Chat, OpenCanvasContext, hub, createRoot, pruneAttachmentDrafts;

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
  ({ default: Chat } = await server.ssrLoadModule("/src/components/workspace/Chat.tsx"));
  ({ OpenCanvasContext } = await server.ssrLoadModule("/src/components/workspace/markdown/CanvasLink.tsx"));
  ({ hub } = await server.ssrLoadModule("/src/lib/api.ts"));
  ({ pruneAttachmentDrafts } = await server.ssrLoadModule("/src/components/workspace/chat/attachmentDrafts.ts"));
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

async function renderChat(t, overrides = {}, opener = null) {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  const root = createRoot(document.getElementById("root"));
  t.after(async () => {
    await act(async () => root.unmount());
    client.clear();
    // Unsent files and typed text outlive the chat, so reset them for the next test.
    pruneAttachmentDrafts([]);
    stored.clear();
  });
  const props = {
    code: "demo", members: [], files: [], permissions: [],
    onPermissionDecided: async () => true,
    onChatEvent() {}, onOpenFile() {}, onOpenPath() {},
    ...overrides,
  };
  const render = (next = {}) => act(async () => root.render(createElement(QueryClientProvider, { client },
    createElement(OpenCanvasContext.Provider, { value: opener }, createElement(Chat, Object.assign(props, next))),
  )));
  await render();
  return { client, render };
}

const text = () => document.getElementById("root").textContent;
/** Opens a task as a click on its summary does; linkedom fires no `toggle` of its own. */
const openTask = (id) => act(async () => {
  const row = document.querySelector(`[data-task-id="${id}"]`);
  row.open = true;
  row.dispatchEvent(new window.Event("toggle"));
});
const button = (name) => Array.from(document.querySelectorAll("button")).find((b) => b.textContent === name);

test("renders a queued message once above the composer, then restores it to history", async (t) => {
  const message = {
    id: 1, kind: "chat", from: "You", body: "Công việc đến đâu rồi?",
    reply_to: null, created_at: 1,
  };
  const request = {
    member_id: 3, label: "Claude", reason: "busy", message_id: message.id, preview: message.body,
  };
  t.mock.method(hub, "messages", async () => [message]);
  const { render } = await renderChat(t, { queued: [request] });
  const root = document.getElementById("root");
  assert.match(root.querySelector(".composer .queued-messages").textContent, /Queued for Claude · Another agent is editing/);
  assert.equal(root.textContent.split(message.body).length, 2);
  assert.doesNotMatch(root.querySelector(".timeline").textContent, /Công việc đến đâu rồi/);

  await render({ queued: [] });
  assert.equal(root.querySelector(".queued-messages"), null);
  assert.match(root.querySelector(".timeline").textContent, /Công việc đến đâu rồi/);
  assert.equal(root.textContent.split(message.body).length, 2);
});

test("a linked interruption offers to copy the original request for review", async (t) => {
  const request = {
    id: 1, kind: "chat", from: "You", body: "@Claude Status?",
    reply_to: null, created_at: 1,
  };
  const notice = {
    id: 2, kind: "event", from: "Hub", body: "Claude was interrupted by a Hub restart.",
    reply_to: request.id, created_at: 2,
  };
  t.mock.method(hub, "messages", async () => [request, notice]);
  await renderChat(t);
  assert.match(text(), /Request #1 · Claude was interrupted by a Hub restart/);
  assert.ok(button("Copy request"));
});

test("shows the loading state, not the empty state, while the first message read is pending", async (t) => {
  const read = Promise.withResolvers();
  t.mock.method(hub, "messages", () => read.promise);
  await renderChat(t);

  assert.match(text(), /Loading messages…/);
  assert.doesNotMatch(text(), /No messages yet\./);

  await act(async () => read.resolve([]));
  assert.doesNotMatch(text(), /Loading messages…/);
  assert.match(text(), /No messages yet\./);
});

test("shows the load error, not the empty state, when the first message read fails", async (t) => {
  const reads = [];
  t.mock.method(hub, "messages", () => {
    const read = Promise.withResolvers();
    reads.push(read);
    return read.promise;
  });
  const { client } = await renderChat(t);

  await act(async () => reads[0].reject(new Error("Hub is down")));
  assert.match(text(), /Could not load messages: Error: Hub is down/);
  assert.doesNotMatch(text(), /No messages yet\./);
  assert.doesNotMatch(text(), /Loading messages…/);

  // The next poll is still in flight: the failed room must not look empty.
  await act(async () => { void client.refetchQueries(); });
  assert.equal(reads.length, 2);
  assert.doesNotMatch(text(), /No messages yet\./);
  assert.doesNotMatch(text(), /Loading messages…/);
  assert.match(text(), /Could not load messages: Error: Hub is down/);
  await act(async () => reads[1].resolve([]));
  assert.match(text(), /No messages yet\./);
  assert.doesNotMatch(text(), /Could not load messages/);
});

test("timeline growth follows the bottom until the reader scrolls up", async (t) => {
  t.mock.method(hub, "messages", async () => []);
  const original = globalThis.ResizeObserver;
  t.after(() => { globalThis.ResizeObserver = original; });
  let resize;
  globalThis.ResizeObserver = class {
    constructor(callback) { this.callback = callback; }
    observe(element) {
      if (element.classList.contains("timeline")) resize = this.callback;
    }
    unobserve() {}
    disconnect() {}
  };
  await renderChat(t);
  const scroll = document.querySelector(".chat-shell .scroll");
  Object.assign(scroll, { scrollHeight: 800, clientHeight: 300, scrollTop: 0 });
  resize();
  assert.equal(scroll.scrollTop, 800);
  scroll.scrollTop = 200;
  scroll.dispatchEvent(new window.Event("scroll"));
  scroll.scrollHeight = 900;
  resize();
  assert.equal(scroll.scrollTop, 200);
  scroll.scrollTop = 590;
  scroll.dispatchEvent(new window.Event("scroll"));
  scroll.scrollHeight = 1000;
  resize();
  assert.equal(scroll.scrollTop, 1000);
});

test("the message box mentions a member whose label has a space without it", async (t) => {
  t.mock.method(hub, "messages", async () => []);
  // linkedom has no selection, which placing the caret after a mention needs.
  window.HTMLElement.prototype.setSelectionRange = () => {};
  window.HTMLElement.prototype.focus = () => {};
  t.after(() => {
    delete window.HTMLElement.prototype.setSelectionRange;
    delete window.HTMLElement.prototype.focus;
  });
  const members = ["Claude", "Claude 2"].map((label, i) => ({
    id: i + 1, label, app: "claude_code", status: "active", labels: [],
  }));
  await renderChat(t, { members, compact: true });
  const box = document.querySelector("#msg");
  const type = async (value) => {
    Object.getOwnPropertyDescriptor(Object.getPrototypeOf(box), "value").set.call(box, value);
    await act(async () => box.dispatchEvent(new window.Event("input", { bubbles: true })));
  };
  const click = (element) => act(async () => element.dispatchEvent(new window.Event("click", { bubbles: true })));

  await click(Array.from(document.querySelectorAll(".sug-chip")).find((chip) => chip.textContent === "@Claude 2"));
  assert.equal(box.value, "@Claude2 ");

  await type("@claude2");
  const suggestions = Array.from(document.querySelectorAll('.suggest-bar [role="option"]'));
  assert.deepEqual(suggestions.map((option) => option.querySelector("b").textContent), ["@Claude 2"]);
  await click(suggestions[0]);
  assert.equal(box.value, "@Claude2 ");
});

test("jumping to the latest message hands focus to the message input", async (t) => {
  t.mock.method(hub, "messages", async () => []);
  await renderChat(t);
  const scroll = document.querySelector(".chat-shell .scroll");
  const focus = t.mock.method(document.querySelector("#msg"), "focus", () => {});
  Object.assign(scroll, { scrollHeight: 800, clientHeight: 300, scrollTop: 0 });
  await act(async () => scroll.dispatchEvent(new window.Event("scroll", { bubbles: true })));
  await act(async () => document.querySelector(".jump-bottom").click());
  assert.equal(scroll.scrollTop, 800);
  assert.equal(focus.mock.callCount(), 1);
});

test("new timeline entries scroll into view until the reader scrolls up", async (t) => {
  t.mock.method(hub, "messages", async () => []);
  const scrolls = t.mock.method(window.HTMLElement.prototype, "scrollIntoView", () => {});
  const member = (id) => ({ id, label: `Agent ${id}`, app: "codex", launched: true, status: "working" });
  const { render } = await renderChat(t);

  let before = scrolls.mock.callCount();
  await render({ members: [member(1)] });
  assert.equal(scrolls.mock.callCount(), before + 1);

  const scroll = document.querySelector(".chat-shell .scroll");
  Object.assign(scroll, { scrollHeight: 800, clientHeight: 300, scrollTop: 0 });
  scroll.dispatchEvent(new window.Event("scroll"));
  before = scrolls.mock.callCount();
  await render({ members: [member(1), member(2)] });
  assert.equal(scrolls.mock.callCount(), before);
});

test("renders every load error and removes them once cleared", async (t) => {
  t.mock.method(hub, "messages", async () => []);
  t.mock.method(hub, "tasks", async () => []);
  const loadErrors = ["Could not refresh the room: Error: offline", "Could not load files: Error: offline"];
  const { render } = await renderChat(t, { loadErrors });
  const alerts = () => Array.from(document.querySelectorAll('[role="alert"]'), (node) => node.textContent);

  assert.deepEqual(alerts(), loadErrors);
  await render({ loadErrors: [] });
  assert.deepEqual(alerts(), []);
});

test("deletes the saved copy when a file is removed during or after its upload", async (t) => {
  t.mock.method(hub, "messages", async () => []);
  const original = globalThis.FileReader;
  t.after(() => { globalThis.FileReader = original; });
  globalThis.FileReader = class {
    readAsDataURL() {
      this.result = "data:text/plain;base64,aGk=";
      queueMicrotask(() => this.onload());
    }
  };
  const uploads = [];
  t.mock.method(hub, "uploadFile", () => {
    const upload = Promise.withResolvers();
    uploads.push(upload);
    return upload.promise;
  });
  const deleted = t.mock.method(hub, "deleteFile", async () => {});
  await renderChat(t);
  const input = document.querySelector('input[type="file"]');
  const attach = (name) => act(async () => {
    Object.defineProperty(input, "files", { configurable: true, value: [new File(["hi"], name, { type: "text/plain" })] });
    input.dispatchEvent(new window.Event("change", { bubbles: true }));
  });
  const remove = (name) => act(async () => document.querySelector(`[aria-label="Remove ${name}"]`).click());
  const deletedIds = () => deleted.mock.calls.map((call) => call.arguments[1]);

  await attach("early.txt");
  await remove("early.txt");
  assert.deepEqual(deletedIds(), []);
  await act(async () => uploads[0].resolve({ id: 11 }));
  assert.deepEqual(deletedIds(), [11]);

  await attach("late.txt");
  await act(async () => uploads[1].resolve({ id: 12 }));
  await remove("late.txt");
  assert.deepEqual(deletedIds(), [11, 12]);
});

/** Chat with stubbed file reads and uploads that stay pending until the test resolves them. */
async function renderWithUploads(t, overrides = {}) {
  t.mock.method(hub, "messages", async () => []);
  const original = globalThis.FileReader;
  t.after(() => { globalThis.FileReader = original; });
  const reads = [];
  globalThis.FileReader = class {
    readAsDataURL(file) {
      reads.push(file.name);
      this.result = "data:text/plain;base64,aGk=";
      queueMicrotask(() => this.onload());
    }
  };
  const uploads = [];
  t.mock.method(hub, "uploadFile", (_code, name) => {
    const upload = { name, ...Promise.withResolvers() };
    uploads.push(upload);
    return upload.promise;
  });
  const deleted = t.mock.method(hub, "deleteFile", async () => {});
  const events = [];
  const { render } = await renderChat(t, { onChatEvent: (event) => events.push(event), ...overrides });
  const attach = (...names) => act(async () => {
    // Queried each time: returning to the room mounts a new input.
    const input = document.querySelector('input[type="file"]');
    const files = names.map((name) => new File(["hi"], name, { type: name.endsWith(".png") ? "image/png" : "text/plain" }));
    Object.defineProperty(input, "files", { configurable: true, value: files });
    input.dispatchEvent(new window.Event("change", { bubbles: true }));
  });
  const finish = (index) => act(async () => uploads[index].resolve({ id: index + 1 }));
  const remove = (name) => act(async () => document.querySelector(`[aria-label="Remove ${name}"]`).click());
  const sent = () => uploads.map((upload) => upload.name);
  // The room changes by remounting the chat under the other room's key.
  const leave = () => render({ code: "other", key: "other" });
  const comeBack = () => render({ code: "demo", key: "demo" });
  const deletedIds = () => deleted.mock.calls.map((call) => call.arguments[1]);
  return { attach, finish, remove, sent, reads, uploads, deleted, deletedIds, events, render, leave, comeBack };
}

const chips = () => Array.from(document.querySelectorAll(".attach-chip"), (chip) =>
  `${chip.querySelector(".attach-name").textContent}: ${chip.querySelector(".attach-sub").textContent}`);
const messageBox = () => document.querySelector("#msg");
const sendButton = () => document.querySelector(".composer-send");
const submitForm = (form) => form.dispatchEvent(new window.Event("submit", { bubbles: true, cancelable: true }));
const submit = () => act(async () => { submitForm(document.querySelector("form.chat-composer")); });
async function typeMessage(value) {
  const box = messageBox();
  // React tracks the value itself, so set it through the prototype setter.
  Object.getOwnPropertyDescriptor(Object.getPrototypeOf(box), "value").set.call(box, value);
  await act(async () => box.dispatchEvent(new window.Event("input", { bubbles: true })));
}
/** Stubs `hub.say` with sends that stay pending until the test settles them. */
function holdSends(t) {
  const sends = [];
  const say = t.mock.method(hub, "say", () => {
    const send = Promise.withResolvers();
    sends.push(send);
    return send.promise;
  });
  return { say, sends };
}

test("reads and uploads at most two files at once", async (t) => {
  const { attach, finish, sent, reads, deleted } = await renderWithUploads(t);

  await attach("a.txt", "b.txt", "c.txt", "d.txt", "e.txt");
  assert.deepEqual(sent(), ["a.txt", "b.txt"]);
  assert.deepEqual(reads, ["a.txt", "b.txt"]);

  await finish(0);
  assert.deepEqual(sent(), ["a.txt", "b.txt", "c.txt"]);

  // A file removed while it waits its turn is never read, sent or deleted.
  await act(async () => document.querySelector('[aria-label="Remove d.txt"]').click());
  await finish(1);
  await finish(2);
  await finish(3);
  assert.deepEqual(sent(), ["a.txt", "b.txt", "c.txt", "e.txt"]);
  assert.deepEqual(reads, ["a.txt", "b.txt", "c.txt", "e.txt"]);
  assert.equal(deleted.mock.callCount(), 0);
});

test("files still waiting keep uploading after leaving the room", async (t) => {
  const { attach, finish, sent, deleted, leave, comeBack } = await renderWithUploads(t);

  await attach("a.txt", "b.txt", "c.txt");
  await leave();
  assert.deepEqual(chips(), [], "another room does not show these files");
  await finish(0);
  await finish(1);
  assert.deepEqual(sent(), ["a.txt", "b.txt", "c.txt"]);
  await finish(2);
  await comeBack();

  assert.deepEqual(chips(), ["a.txt: 2 B", "b.txt: 2 B", "c.txt: 2 B"]);
  assert.equal(sendButton().disabled, false);
  assert.equal(deleted.mock.callCount(), 0);
});

test("leaving and returning keeps ready, uploading and failed files and their previews", async (t) => {
  const revoked = t.mock.method(URL, "revokeObjectURL");
  const { attach, finish, uploads, deleted, leave, comeBack, remove } = await renderWithUploads(t);

  await attach("shot.png", "late.txt", "bad.txt");
  await finish(0);
  const preview = document.querySelector(".attach-thumb").getAttribute("src");
  await leave();
  await comeBack();
  assert.deepEqual(chips(), ["shot.png: 2 B", "late.txt: Uploading…", "bad.txt: Uploading…"]);
  assert.equal(document.querySelector(".attach-thumb").getAttribute("src"), preview);

  await leave();
  await finish(1);
  await act(async () => uploads[2].reject(new Error("disk full")));
  await comeBack();
  assert.deepEqual(chips(), ["shot.png: 2 B", "late.txt: 2 B", "bad.txt: Error: disk full"]);
  assert.equal(revoked.mock.callCount(), 0);
  assert.equal(deleted.mock.callCount(), 0);

  await remove("shot.png");
  assert.deepEqual(revoked.mock.calls.map((call) => call.arguments[0]), [preview]);
});

test("a file removed during its upload is deleted even after leaving the room", async (t) => {
  const { attach, finish, remove, deletedIds, events, leave, comeBack } = await renderWithUploads(t);

  await attach("gone.txt", "also.txt");
  await remove("gone.txt");
  await leave();
  await finish(0);
  assert.deepEqual(deletedIds(), [1]);
  assert.deepEqual(events, [], "no chat of that room is open");

  await comeBack();
  await remove("also.txt");
  await leave();
  await comeBack();
  await finish(1);
  assert.deepEqual(deletedIds(), [1, 2]);
  assert.deepEqual(events, [{ kind: "uploadDiscarded" }]);
  assert.deepEqual(chips(), []);
});

test("a send that succeeds after leaving the room clears the sent files and text", async (t) => {
  stored.set("strix.draft.demo", "hello");
  const { say, sends } = holdSends(t);
  const { attach, finish, deleted, leave, comeBack } = await renderWithUploads(t);
  await attach("a.txt");
  await finish(0);
  await submit();

  await leave();
  await act(async () => sends[0].resolve());
  await comeBack();

  assert.deepEqual(chips(), []);
  assert.equal(messageBox().value, "");
  assert.deepEqual(say.mock.calls[0].arguments, ["demo", "hello", [1]]);
  assert.equal(deleted.mock.callCount(), 0);
});

test("returning mid-send cannot send twice, and success clears the chat on screen", async (t) => {
  stored.set("strix.draft.demo", "hello");
  const revoked = t.mock.method(URL, "revokeObjectURL");
  const { say, sends } = holdSends(t);
  const { attach, finish, events, leave, comeBack } = await renderWithUploads(t);
  await attach("shot.png");
  await finish(0);
  await submit();

  await leave();
  await comeBack();
  assert.equal(messageBox().value, "hello");
  assert.equal(sendButton().disabled, true);
  assert.equal(document.querySelector('[aria-label="Remove shot.png"]').disabled, true);
  await submit();
  assert.equal(say.mock.callCount(), 1);

  await act(async () => sends[0].resolve());
  assert.deepEqual(chips(), []);
  assert.equal(messageBox().value, "");
  assert.equal(revoked.mock.callCount(), 1);
  assert.deepEqual(events, [{ kind: "messageSent", hasAttachments: true }]);
});

test("submitting twice before React re-renders sends once", async (t) => {
  stored.set("strix.draft.demo", "hello");
  t.mock.method(hub, "messages", async () => []);
  const { say, sends } = holdSends(t);
  await renderChat(t);

  await act(async () => {
    const form = document.querySelector("form.chat-composer");
    submitForm(form);
    submitForm(form);
  });
  assert.equal(say.mock.callCount(), 1);
  await act(async () => sends[0].resolve());
  assert.equal(messageBox().value, "");
});

test("text typed after returning mid-send stays when the send succeeds", async (t) => {
  stored.set("strix.draft.demo", "hello");
  const { sends } = holdSends(t);
  const { leave, comeBack } = await renderWithUploads(t);
  await submit();

  await leave();
  await comeBack();
  await typeMessage("hello again");
  await act(async () => sends[0].resolve());

  assert.equal(messageBox().value, "hello again");
  assert.equal(stored.get("strix.draft.demo"), "hello again");
});

test("a send that fails after leaving the room keeps the files and text", async (t) => {
  stored.set("strix.draft.demo", "hello");
  const { sends } = holdSends(t);
  const { attach, finish, deleted, leave, comeBack } = await renderWithUploads(t);
  await attach("a.txt");
  await finish(0);
  await submit();

  await leave();
  await act(async () => sends[0].reject(new Error("Hub is down")));
  await comeBack();

  assert.deepEqual(chips(), ["a.txt: 2 B"]);
  assert.equal(messageBox().value, "hello");
  assert.equal(sendButton().disabled, false);
  assert.equal(deleted.mock.callCount(), 0);
});

test("a send that fails after returning shows the error in the chat on screen", async (t) => {
  stored.set("strix.draft.demo", "hello");
  const { sends } = holdSends(t);
  const { leave, comeBack } = await renderWithUploads(t);
  await submit();

  await leave();
  await comeBack();
  await act(async () => sends[0].reject(new Error("Hub is down")));

  assert.match(text(), /Error: Hub is down/);
  assert.equal(messageBox().value, "hello");
  assert.equal(sendButton().disabled, false);
});

test("a project file attached before leaving is not linked twice on return", async (t) => {
  // The composer focuses the message box in a frame after linking.
  const frame = globalThis.requestAnimationFrame;
  t.after(() => { globalThis.requestAnimationFrame = frame; });
  globalThis.requestAnimationFrame = () => 0;
  // Linkedom lacks the native dialog API.
  const createElement = document.createElement.bind(document);
  t.mock.method(document, "createElement", (name, ...args) => {
    const element = createElement(name, ...args);
    if (name === "dialog") element.showModal = () => element.setAttribute("open", "");
    return element;
  });
  const entry = (name) => ({ path: name, name, dir: false, bytes: 2 });
  t.mock.method(hub, "projectFiles", async () => ({ entries: [entry("a.md"), entry("b.md")], truncated: false }));
  const link = t.mock.method(hub, "linkFile", async (_code, path) => ({ id: path === "a.md" ? 1 : 2, linked: true }));
  const { leave, comeBack } = await renderWithUploads(t, { hasFolder: true });
  const pick = async (...names) => {
    await act(async () => button("From project folder").click());
    await act(async () => new Promise((resolve) => setTimeout(resolve, 0)));
    for (const name of names) {
      await act(async () => document.querySelector(`[data-project-row] [title="${name}"]`).closest("button").click());
    }
    await act(async () => button("Add files").click());
  };

  await pick("a.md");
  await leave();
  await comeBack();
  await pick("a.md", "b.md");

  assert.deepEqual(chips(), ["a.md: Project file · linked", "b.md: Project file · linked"]);
  assert.deepEqual(link.mock.calls.map((call) => call.arguments[1]), ["a.md", "b.md"]);
});

test("dropping a deleted room forgets its files without deleting or restoring them", async (t) => {
  const revoked = t.mock.method(URL, "revokeObjectURL");
  const { attach, finish, sent, deleted, leave, comeBack } = await renderWithUploads(t);
  await attach("shot.png", "late.txt", "next.txt", "queued.txt");
  await finish(0);
  await leave();

  await act(async () => pruneAttachmentDrafts(["other"]));
  await finish(1);
  await finish(2);
  await comeBack();

  assert.deepEqual(chips(), []);
  assert.deepEqual(sent(), ["shot.png", "late.txt", "next.txt"], "a queued file of a dropped room is not uploaded");
  assert.equal(revoked.mock.callCount(), 1);
  assert.equal(deleted.mock.callCount(), 0);
});

test("the clocks of a working agent and a running task read the same durations", async (t) => {
  t.mock.method(Date, "now", () => 1_800_000_000_000);
  const tool = { tool: "Read", detail: "a.ts", title: null };
  const activity = {
    started_at: 1_800_000_000 - 65, steps: [], current: { ...tool, started_at: 1_800_000_000 - 5 },
    recent: [{ ...tool, seconds: 3725 }],
  };
  const worker = (id, label) => ({
    id, label, app: "claude", status: "working", launched: true, model: null, effort: null,
    wake_error: null, writer: true, master: id === 1, labels: [], activity,
  });
  const running = {
    id: 7, member_id: 2, provider: "claude", label: "Code", title: "Build", state: "running",
    waiting_for: null, wait: null, can_request_review: false, note: null,
    run_seconds: 0, tool_count: 0, steps: [], tools: [],
  };
  t.mock.method(hub, "messages", async () => []);
  t.mock.method(hub, "tasks", async () => [{ id: 1, message_id: null, created_at: 400, tasks: [running] }]);
  await renderChat(t, { members: [worker(1, "Claude"), worker(2, "Code")] });

  // The agent's own card: the time of the running tool, then each finished one when opened.
  const line = document.querySelector(".act-line");
  assert.equal(line.querySelector(".act-time").textContent, "5s");
  await act(async () => line.click());
  assert.equal(document.querySelector(".act-recent .act-time").textContent, "1h 02m");
  // The agent running a task keeps its own line at the bottom.
  assert.equal(document.querySelectorAll(".act-line").length, 2);

  await openTask(7);
  assert.equal(taskRow(7).querySelector("li.cur .num").textContent, "5s");
  assert.equal(taskRow(7).querySelector(".task-tools li .num").textContent, "1h 02m");
});

test("only user messages use bubbles and provider controls follow the reply", async (t) => {
  const names = ["You", "Claude", "Antigravity", "Codex", "Unknown"];
  const read = Promise.withResolvers();
  t.mock.method(hub, "messages", () => read.promise);
  await renderChat(t);
  await act(async () => read.resolve(names.map((from, id) => ({
    id: id + 1, from, kind: "chat", created_at: id + 1, body: "**hello**",
  }))));
  assert.ok(document.querySelector(".me .bubble"));
  assert.equal(document.querySelector(".them .bubble"), null);
  const replies = [...document.querySelectorAll(".them")];
  assert.deepEqual(replies.map((r) => r.querySelector(".prov-badge").className.trim()),
    ["prov-badge c-claude", "prov-badge c-agy", "prov-badge c-codex", "prov-badge"]);
  for (const reply of replies) {
    assert.ok(reply.querySelector(".prov-badge svg"));
    const footer = reply.querySelector(".reply-content + .reply-footer");
    assert.match(footer.textContent, /Raw.*Copy.*\d/);
  }
  await act(async () => button("Raw").click());
  assert.equal(replies[0].querySelector(".reply-raw").textContent, "**hello**");
});

test("a reply shows the skills the agent used before its time, and a reply without skills shows none", async (t) => {
  const read = Promise.withResolvers();
  t.mock.method(hub, "messages", () => read.promise);
  await renderChat(t);
  await act(async () => read.resolve([
    { id: 1, from: "Claude", kind: "chat", created_at: 1, body: "Done.",
      skills: [{ skill_id: 4, revision: 3, name: "Reply style" }, { skill_id: 5, revision: 1, name: "Code review" }] },
    { id: 2, from: "Codex", kind: "chat", created_at: 2, body: "Plain reply." },
  ]));
  const [withSkills, without] = [...document.querySelectorAll(".them")];
  const tags = [...withSkills.querySelectorAll(".reply-footer .skill-used-tag")];
  assert.deepEqual(tags.map((tag) => tag.textContent), [
    "Used skill: Reply style \u00b7 Rev 3",
    "Used skill: Code review \u00b7 Rev 1",
  ]);
  assert.equal(tags[0].getAttribute("title"), "Used skill: Reply style \u00b7 Rev 3");
  assert.ok(tags[0].querySelector("svg"));
  assert.equal(tags[1].nextElementSibling.className, "", "the timestamp comes after the tags");
  assert.equal(without.querySelector(".skill-used-tag"), null);
  assert.equal(document.querySelector(".composer-box .skill-used-tag"), null);
});

test("both senders render safe Markdown tables and only table users get a raw toggle", async (t) => {
  const read = Promise.withResolvers();
  t.mock.method(hub, "messages", () => read.promise);
  await renderChat(t);
  const body = "<script>alert(1)</script>\n\n| A | B |\n|---|---|\n| <img src=x onerror=alert(1)> | **bold** |";
  await act(async () => read.resolve(["You", "You", "Claude"].map((from, id) => ({
    id: id + 1, from, kind: "chat", created_at: id + 1, body: id ? body : "short",
  }))));
  assert.equal(document.querySelector(".me:not(.with-table) button"), null);
  assert.equal(document.querySelectorAll(".md-frame table strong").length, 2);
  assert.equal(document.querySelector(".me img, .me script"), null);
  const user = document.querySelector(".me.with-table");
  assert.match(user.textContent, /<script>alert/);
  assert.match(user.textContent, /<img src=x/);
  assert.match(user.textContent, /2 columns × 1 row/);
  await act(async () => user.querySelector(".meta button").click());
  assert.equal(user.querySelector("pre").textContent, body);
  assert.equal(user.querySelector("table"), null);
  await act(async () => user.querySelector(".meta button").click());
  assert.ok(user.querySelector("table"));
});

test("user messages without tables preserve literal Markdown, whitespace and links", async (t) => {
  const read = Promise.withResolvers();
  t.mock.method(hub, "messages", () => read.promise);
  await renderChat(t);
  const body = "# Heading\n\n1. *literal*  [link](https://x.y)\n  end";
  await act(async () => read.resolve(["You", "Codex"].map((from, id) => ({
    id: id + 1, from, kind: "chat", created_at: id + 1, body,
  }))));
  const user = document.querySelector(".me");
  assert.equal(user.querySelector(".msg-body")?.textContent, body);
  assert.equal(user.querySelector("button, a, em, ol, h1, .md-reply"), null);
  assert.ok(document.querySelector(".them h1"));
  assert.ok(document.querySelector(".them ol .md-link"));
});

test("artboard paths in messages become chips that open Canvas, and a web link never nests a button", async (t) => {
  const opened = [];
  const read = Promise.withResolvers();
  t.mock.method(hub, "messages", () => read.promise);
  await renderChat(t, {}, { folder: "C:\\proj", open: (ref) => opened.push(ref) });
  const login = ".strix/canvas/Home/Login.html";
  await act(async () => read.resolve([
    {
      id: 1, from: "You", kind: "chat", created_at: 1,
      body: `Look at ${login}, then C:\\proj\\.strix\\canvas\\Home\\Other.html but not C:\\other\\.strix\\canvas\\Home\\X.html.`,
    },
    {
      id: 2, from: "Codex", kind: "chat", created_at: 2,
      body: `Plain ${login} and \`${login}\` and [the design](${login}) and [see ${login}](https://example.com/x).`,
    },
  ]));
  const chips = (root) => [...root.querySelectorAll("button.file-chip")].map((chip) => chip.textContent);

  const user = document.querySelector(".me .msg-body");
  assert.deepEqual(chips(user), ["Home/Login.html", "Home/Other.html"]);
  assert.match(user.textContent, /Look at Home\/Login\.html, then Home\/Other\.html but not C:\\other\\\.strix.*X\.html\.$/);
  await act(async () => user.querySelector("button.file-chip").click());
  assert.deepEqual(opened, [{ page: "Home", file: "Login.html" }]);

  const reply = document.querySelector(".them .reply-content");
  assert.deepEqual(chips(reply), ["Home/Login.html", "Home/Login.html", "Home/Login.html"]);
  assert.equal(reply.querySelector("code.inline-code"), null);
  const link = reply.querySelector("button.md-link");
  assert.equal(link.querySelector("button"), null);
  assert.match(link.textContent, /see \.strix\/canvas\/Home\/Login\.html/);
  assert.equal(reply.querySelectorAll("button button").length, 0);
  await act(async () => reply.querySelectorAll("button.file-chip")[1].click());
  assert.equal(opened.length, 2);
});

test("artboard paths stay plain text outside a room", async (t) => {
  const read = Promise.withResolvers();
  t.mock.method(hub, "messages", () => read.promise);
  await renderChat(t);
  await act(async () => read.resolve([
    { id: 1, from: "You", kind: "chat", created_at: 1, body: "See .strix/canvas/Home/Login.html" },
    { id: 2, from: "Codex", kind: "chat", created_at: 2, body: "`.strix/canvas/Home/Login.html`" },
  ]));
  assert.equal(document.querySelector(".me .msg-body").textContent, "See .strix/canvas/Home/Login.html");
  assert.equal(document.querySelector(".them code.inline-code").textContent, ".strix/canvas/Home/Login.html");
  assert.equal(document.querySelector("button.file-chip"), null);
});

test("expanding and closing a table leaves the message formatted", async (t) => {
  // Linkedom lacks the native dialog API.
  const createElement = document.createElement.bind(document);
  t.mock.method(document, "createElement", (name, ...args) => {
    const element = createElement(name, ...args);
    if (name === "dialog") {
      element.showModal = () => element.setAttribute("open", "");
      element.close = () => element.removeAttribute("open");
    }
    return element;
  });
  const read = Promise.withResolvers();
  t.mock.method(hub, "messages", () => read.promise);
  await renderChat(t);
  await act(async () => read.resolve([{
    id: 1, from: "You", kind: "chat", created_at: 1, body: "| A | B |\n|---|---|\n| a | b |",
  }]));
  // Outside a room there is no preview panel, so the button announces its dialog.
  assert.equal(button("Expand").getAttribute("aria-haspopup"), "dialog");
  assert.equal(button("Expand").getAttribute("aria-pressed"), null);
  await act(async () => button("Expand").click());
  assert.ok(document.querySelector("dialog[open] table"));
  await act(async () => button("Close").click());
  assert.equal(document.querySelector("dialog"), null);
  assert.ok(document.querySelector(".me table"));
  assert.equal(button("Raw").getAttribute("aria-pressed"), "false");
});

test("a diagram in a user message stays code and is never drawn", async (t) => {
  const read = Promise.withResolvers();
  t.mock.method(hub, "messages", () => read.promise);
  await renderChat(t);
  const body = "| A | B |\n|---|---|\n| x | y |\n\n```mermaid\nflowchart LR\n  A --> B\n```";
  await act(async () => read.resolve([{ id: 1, from: "You", kind: "chat", created_at: 1, body }]));
  const user = document.querySelector(".me.with-table");
  assert.equal(user.querySelector(".md-graph"), null);
  assert.match(user.querySelector(".code-block").textContent, /flowchart LR/);
  assert.equal(user.querySelectorAll(".md-frame").length, 1);
});

const longHistory = () => Array.from({ length: 1000 }, (_, i) => ({
  id: i + 1, kind: "chat", from: "Claude", body: `**DONE** message ${i + 1}.`, reply_to: null, created_at: i + 1,
}));

/** Scrolls the chat and lets the virtualizer react, as a browser does after moving `scrollTop`. */
async function scrollTo(top) {
  const scroll = document.querySelector(".chat-shell .scroll");
  Object.assign(scroll, { scrollHeight: 54_000, clientHeight: VIEWPORT_HEIGHT, scrollTop: top });
  await act(async () => scroll.dispatchEvent(new window.Event("scroll", { bubbles: true })));
}

const rowNumbers = () => Array.from(document.querySelectorAll(".timeline-row"), (row) => Number(row.dataset.index) + 1);

test("a long chat mounts only the rows near the viewport", async (t) => {
  const history = longHistory();
  t.mock.method(hub, "messages", async (_code, after) => history.filter((m) => m.id > after));
  await renderChat(t);

  await scrollTo(27_000);
  const middle = rowNumbers();
  assert.ok(middle.length > 0 && middle.length < 50, `mounted ${middle.length} rows`);
  // Rows not seen yet have an estimated height, so only check that this is the middle of the history.
  assert.ok(middle[0] > 100 && middle.at(-1) < 900, `rows ${middle[0]}-${middle.at(-1)}`);

  await scrollTo(200_000);
  assert.ok(rowNumbers().includes(1000));
  assert.ok(!rowNumbers().includes(middle[0]));
});

test("a row the reader used keeps its state after scrolling away", async (t) => {
  const history = longHistory();
  t.mock.method(hub, "messages", async (_code, after) => history.filter((m) => m.id > after));
  await renderChat(t);

  await scrollTo(0);
  await act(async () => document.querySelector('[data-index="0"] [aria-pressed]').click());
  assert.ok(document.querySelector('[data-index="0"] .reply-raw'));

  await scrollTo(27_000);
  assert.ok(document.querySelector('[data-index="0"] .reply-raw'), "the used row was unmounted");
  assert.equal(document.querySelector('[data-index="1"]'), null);
});

test("a task with a stuck review offers another round", async (t) => {
  const task = {
    id: 7, member_id: 1, provider: "claude", label: "Code", title: "Build", state: "needs_user",
    waiting_for: null, can_request_review: true, note: "Independent review round 2 left open findings.",
    run_seconds: 0, tool_count: 0, steps: [], tools: [],
  };
  let plans = [{ id: 1, message_id: null, created_at: 400, tasks: [task] }];
  t.mock.method(hub, "messages", async () => []);
  t.mock.method(hub, "tasks", async () => plans);
  const action = t.mock.method(hub, "taskAction", async () => {
    plans = [{ ...plans[0], tasks: [{ ...task, state: "queued", can_request_review: false }] }];
  });
  await renderChat(t);
  await openTask(7);
  const button = () => [...document.querySelectorAll(".task-acts button")]
    .find((item) => item.textContent.trim() === "Request review");
  assert.ok(button(), document.body.textContent);
  await act(async () => button().click());
  assert.deepEqual(action.mock.calls.map((call) => call.arguments), [[7, "review"]]);
  assert.equal(button(), undefined);
});

test("a long chat renders a message again only when that message changes", async (t) => {
  // Tall enough to mount every row, so this measures memoization rather than virtualization.
  viewportHeight = 100_000;
  t.after(() => { viewportHeight = VIEWPORT_HEIGHT; });
  const message = (id) => ({
    id, kind: "chat", from: id % 2 ? "You" : "Claude", body: `**DONE** message ${id}`,
    reply_to: null, created_at: id,
  });
  const history = Array.from({ length: 200 }, (_, i) => message(i + 1));
  // Provider messages of a task are shown inside its task block, not in the timeline.
  const talk = [301, 302].map((id) => ({
    ...message(id), from: "Claude", body: `@Codex talk ${id}`, task_id: 7,
  }));
  const task = {
    id: 7, member_id: 1, provider: "claude", label: "Code", title: "Build", state: "running",
    waiting_for: null, note: null, run_seconds: 0, tool_count: 0, steps: [], tools: [],
  };
  const plan = (toolCount) => [{ id: 1, message_id: null, created_at: 400, tasks: [{ ...task, tool_count: toolCount }] }];
  let messages = [...history, ...talk];
  let plans = plan(0);
  // A task message is parsed each time it renders.
  let parsed = 0;
  const lexer = marked.lexer.bind(marked);
  t.mock.method(marked, "lexer", (source, options) => {
    if (source.startsWith("talk ")) parsed += 1;
    return lexer(source, options);
  });
  t.mock.method(hub, "messages", async (_code, after) => messages.filter((m) => m.id > after));
  t.mock.method(hub, "tasks", async () => plans);
  // Each render of a message formats its `created_at` once, which equals its ID here.
  let rendered = [];
  const format = Date.prototype.toLocaleTimeString;
  t.mock.method(Date.prototype, "toLocaleTimeString", function (...args) {
    rendered.push(this.getTime() / 1000);
    return format.apply(this, args);
  });
  const member = (activity) => ({
    id: 1, label: "Claude", app: "claude", status: "working", launched: true,
    model: null, effort: null, wake_error: null, writer: true, master: true, labels: [], activity,
  });
  const { client, render } = await renderChat(t, { members: [member(null)] });
  const changes = {};
  const talkRenders = {};
  const measure = async (name, change) => {
    rendered = [];
    parsed = 0;
    await change();
    talkRenders[name] = parsed;
    changes[name] = [...new Set(rendered)];
  };
  assert.equal(new Set(rendered).size, 200);
  parsed = 0;
  await openTask(7);
  assert.ok(parsed >= talk.length);

  await measure("activity", () => render({
    members: [member({ started_at: 1, steps: [], current: null, recent: [] })],
  }));
  await measure("tasks", async () => {
    plans = plan(3);
    await act(async () => { await client.refetchQueries({ queryKey: ["room", "demo", "tasks"] }); });
  });
  await measure("permissions", () => render({ permissions: [] }));
  await measure("new message", async () => {
    messages = [...history, ...talk, message(401)];
    await act(async () => { await client.refetchQueries({ queryKey: ["room", "demo", "messages"] }); });
  });
  await measure("attachment", () => render({ files: [{
    id: 9, message_id: 4, from: "Claude", path: "notes.txt", name: "notes.txt", mime: "text/plain",
    bytes: 1, note: null, created_at: 4,
  }] }));

  t.diagnostic(`messages rendered: ${Object.entries(changes).map(([k, v]) => `${k}=${v.length}`).join(", ")}`);
  t.diagnostic(`task messages rendered: ${Object.entries(talkRenders).map(([k, v]) => `${k}=${v}`).join(", ")}`);
  assert.match(text(), /talk 301/);
  assert.match(text(), /message 401/);
  assert.match(text(), /notes\.txt/);
  assert.deepEqual(changes, {
    activity: [], tasks: [], permissions: [], "new message": [401], attachment: [4],
  });
  assert.deepEqual(talkRenders, { activity: 0, tasks: 0, permissions: 0, "new message": 0, attachment: 0 });

  // A renamed member must still reach the task message that mentions it.
  await render({ members: [member(null), { ...member(null), id: 2, label: "codex", app: "codex" }] });
  assert.match(text(), /Claude → codex/);
});

test("hiding the chat, as the full-screen Canvas does, keeps its rows and their state", async (t) => {
  const history = longHistory();
  t.mock.method(hub, "messages", async (_code, after) => history.filter((m) => m.id > after));
  const original = globalThis.ResizeObserver;
  const originalFrame = [globalThis.requestAnimationFrame, globalThis.cancelAnimationFrame];
  t.after(() => {
    globalThis.ResizeObserver = original;
    [globalThis.requestAnimationFrame, globalThis.cancelAnimationFrame] = originalFrame;
    viewportHeight = VIEWPORT_HEIGHT;
  });
  // The composer's dock observer defers its work to a frame.
  globalThis.requestAnimationFrame = () => 0;
  globalThis.cancelAnimationFrame = () => {};
  const observers = [];
  globalThis.ResizeObserver = class {
    constructor(callback) { this.elements = new Set(); this.callback = callback; observers.push(this); }
    observe(element) { this.elements.add(element); }
    unobserve(element) { this.elements.delete(element); }
    disconnect() { this.elements.clear(); }
  };
  const resize = () => act(async () => {
    for (const observer of observers) {
      if (observer.elements.size) observer.callback([...observer.elements].map((target) => ({ target })), observer);
    }
  });
  await renderChat(t);
  await scrollTo(0);
  await act(async () => document.querySelector('[data-index="0"] [aria-pressed]').click());
  const row = document.querySelector('[data-index="0"]');
  const mounted = rowNumbers();
  const height = () => document.querySelector(".timeline-rows").style.height;
  const before = height();

  // A `display: none` element reports no size.
  viewportHeight = 0;
  const scroll = document.querySelector(".chat-shell .scroll");
  scroll.clientHeight = 0;
  for (const element of document.querySelectorAll(".timeline-row")) {
    Object.defineProperty(element, "offsetHeight", { configurable: true, get: () => viewportHeight && ROW_HEIGHT });
  }
  await resize();
  assert.deepEqual(rowNumbers(), mounted);
  assert.equal(height(), before);

  viewportHeight = VIEWPORT_HEIGHT;
  scroll.clientHeight = VIEWPORT_HEIGHT;
  await resize();
  assert.equal(document.querySelector('[data-index="0"]'), row);
  assert.ok(row.querySelector(".reply-raw"));
});

test("a row measured for the first time across the top edge keeps the text below it still", async () => {
  const { keepsReadingPosition } = await server.ssrLoadModule("/src/components/workspace/chat/useVirtualRows.ts");
  const crossing = { start: 900, end: 990 };
  assert.equal(keepsReadingPosition(crossing, 950, false), true);
  // A measured row that grows across the edge, such as a streaming reply, grows below the reading position.
  assert.equal(keepsReadingPosition(crossing, 950, true), false);
  assert.equal(keepsReadingPosition(crossing, 1000, true), true);
  assert.equal(keepsReadingPosition(crossing, 900, false), false);
});

test("only the latest used rows stay mounted, so a long session does not keep them all", async () => {
  const { keepRecent, KEPT_ROWS } = await server.ssrLoadModule("/src/components/workspace/chat/useVirtualRows.ts");
  let keys = [];
  for (let i = 0; i < KEPT_ROWS + 5; i++) keys = keepRecent(keys, `m${i}`);
  assert.equal(keys.length, KEPT_ROWS);
  assert.equal(keys[0], "m5");

  // Used again, an old row is the last to be dropped. The newest one changes nothing.
  keys = keepRecent(keys, "m5");
  assert.equal(keys.at(-1), "m5");
  assert.equal(keys.length, KEPT_ROWS);
  assert.equal(keepRecent(keys, "m5"), keys);
});

test("clicking a reply Used skill tag opens a read-only revision modal and previews its documents", async (t) => {
  const read = Promise.withResolvers();
  t.mock.method(hub, "messages", () => read.promise);
  const revMock = t.mock.method(hub, "skillRevision", async () => ({
    id: 4,
    name: "Release notes format",
    description: "Use when writing release notes.",
    enabled: true,
    revision: 2,
    revision_id: 22,
    archived: false,
    updated_at: 1734700000,
    created_at: 1734600000,
    proposed_by: null,
    document_count: 2,
    script_count: 1,
    instructions: "Follow release-template.md.",
    documents: [
      { id: 10, name: "release-template.md", media_type: "text/markdown", size_bytes: 512, sha256: "a" },
      { id: 11, name: "labels.json", media_type: "application/json", size_bytes: 256, sha256: "b" },
    ],
    // Shares id 10 with a document: each kind is loaded and cached on its own.
    scripts: [{ id: 10, name: "check.sh", interpreter: "sh", size_bytes: 128, sha256: "c" }],
  }));
  const scriptMock = t.mock.method(hub, "skillScript", async () => ({
    id: 10, name: "check.sh", interpreter: "sh", size_bytes: 128, sha256: "c", content: "#!/bin/sh\necho checked",
  }));
  const docMock = t.mock.method(hub, "skillDocument", async () => ({
    id: 10,
    name: "release-template.md",
    media_type: "text/markdown",
    size_bytes: 512,
    sha256: "a",
    content: "## Highlights\n- Lead with user changes.",
  }));

  await renderChat(t);
  await act(async () => read.resolve([
    {
      id: 1,
      from: "Claude",
      kind: "chat",
      
      created_at: 1,
      body: "Done.",
      skills: [{ skill_id: 4, revision: 2, name: "Release notes format", documents: ["release-template.md"] }],
    },
  ]));

  const tag = document.querySelector(".reply-footer button.skill-used-tag");
  assert.ok(tag, "Used skill tag is a clickable button");
  await act(async () => tag.click());

  assert.equal(revMock.mock.callCount(), 1);
  assert.deepEqual(revMock.mock.calls[0].arguments, [4, 2]);
  const dialog = document.querySelector('[role="dialog"]');
  assert.ok(dialog);
  assert.match(dialog.textContent, /Release notes format/);
  assert.match(dialog.textContent, /Revision 2/);
  assert.match(dialog.textContent, /Follow release-template\.md\./);
  assert.match(dialog.textContent, /release-template\.md.*Delivered/);
  assert.match(dialog.textContent, /labels\.json/);

  await act(async () => document.querySelector('button[aria-label="Preview release-template.md"]').click());
  assert.equal(docMock.mock.callCount(), 1);
  assert.deepEqual(docMock.mock.calls[0].arguments, [4, 2, 10]);
  const dialogs = document.querySelectorAll('[role="dialog"]');
  assert.equal(dialogs.length, 2);
  assert.match(dialogs[1].textContent, /## Highlights/);
  await act(async () => [...dialogs[1].querySelectorAll("button")].find((b) => b.textContent === "Close").click());

  // The revision lists its scripts read-only, with the interpreter, and previews one from the Hub.
  assert.match(dialog.textContent, /Scripts/);
  assert.match(dialog.textContent, /check\.sh.*sh.*128 B/);
  assert.doesNotMatch(dialog.textContent, /check\.sh.*Delivered/);
  await act(async () => document.querySelector('button[aria-label="Preview check.sh"]').click());
  assert.equal(scriptMock.mock.callCount(), 1);
  assert.deepEqual(scriptMock.mock.calls[0].arguments, [4, 2, 10]);
  assert.equal(docMock.mock.callCount(), 1);
  assert.match(document.querySelectorAll('[role="dialog"]')[1].textContent, /echo checked/);
});

const waitingTask = (id, fields) => ({
  id, member_id: 1, provider: "claude", label: "Code", title: `Task ${id}`, state: "queued",
  waiting_for: null, wait: null, can_request_review: false, note: null,
  run_seconds: 0, tool_count: 0, steps: [], tools: [], ...fields,
});
const taskRow = (id) => document.querySelector(`[data-task-id="${id}"]`);
const status = (id) => taskRow(id).querySelector(".task-status").textContent;

test("a task builds its details only while it is open", async (t) => {
  const task = waitingTask(1, { state: "done", note: "All done.", tool_count: 3 });
  t.mock.method(hub, "messages", async () => []);
  t.mock.method(hub, "tasks", async () => [{ id: 1, message_id: null, created_at: 400, tasks: [task] }]);
  await renderChat(t);
  assert.equal(taskRow(1).querySelector(".task-detail"), null);

  await openTask(1);
  assert.match(taskRow(1).querySelector(".task-detail").textContent, /All done\./);

  await act(async () => {
    taskRow(1).open = false;
    taskRow(1).dispatchEvent(new window.Event("toggle"));
  });
  assert.equal(taskRow(1).querySelector(".task-detail"), null);
});

test("a dependency wait opens the blocking task", async (t) => {
  const blocked = waitingTask(2, {
    state: "waiting_dep", waiting_for: "Design",
    wait: { kind: "dependencies", tasks: [{ id: 1, label: "Design", title: "Draw it" }] },
  });
  const plans = [
    { id: 1, message_id: null, created_at: 400, tasks: [waitingTask(1, { label: "Design" })] },
    { id: 2, message_id: null, created_at: 500, tasks: [blocked] },
  ];
  t.mock.method(hub, "messages", async () => []);
  t.mock.method(hub, "tasks", async () => plans);
  await renderChat(t);

  assert.equal(status(2), "Waiting for design");
  await openTask(2);
  assert.match(taskRow(2).textContent, /#1 Design: Draw it/);
  assert.equal(taskRow(1).open, undefined);
  await act(async () => taskRow(2).querySelector(".task-status .task-link").click());
  assert.equal(taskRow(1).open, true);
});

test("a waiting task says who must act and when Strix retries", async (t) => {
  const tasks = [
    waitingTask(1, {
      state: "needs_user", note: "Which color?", wait: { kind: "user", question: "Which color?" },
    }),
    waitingTask(2, {
      state: "waiting_provider", waiting_for: "Codex",
      wait: { kind: "provider", question: "@Codex which API?", retry_at: 1_800_000_000 },
    }),
    waitingTask(3, { wait: { kind: "quota", retry_at: 1_800_000_000 } }),
    waitingTask(4, { wait: { kind: "quota", retry_at: null } }),
    waitingTask(5, { state: "failed", wait: { kind: "retry", retry_at: 1_800_000_000 } }),
  ];
  t.mock.method(hub, "messages", async () => []);
  t.mock.method(hub, "tasks", async () => [{ id: 1, message_id: null, created_at: 400, tasks }]);
  await renderChat(t);

  for (const task of tasks) await openTask(task.id);

  assert.equal(status(1), "Waiting for you");
  assert.equal(taskRow(1).textContent.split("Which color?").length, 2, "the question is shown once");
  assert.match(status(2), /^Waiting for Codex · retries \w{3} \d+/);
  assert.match(taskRow(2).textContent, /Codex needs to answer\. @Codex which API\?/);
  assert.match(status(3), /^Waiting for quota · retries \w{3} \d+/);
  assert.equal(status(4), "Waiting for quota");
  assert.match(taskRow(4).textContent, /The reset time is unknown/);
  assert.match(status(5), /^Failed · retries /);
});

test("a task waiting for approval leads to the permission card", async (t) => {
  const task = waitingTask(1, { state: "needs_user", wait: { kind: "approval", request_id: 9 } });
  const permission = {
    id: 9, member_id: 1, from: "Claude", provider: "claude", tool_name: "Bash", command: "cargo test",
    rule: "Bash(cargo test)", agy_rule: null, rules: [], dangerous: false, in_turn: false, once_only: false,
    script_trust: false, already_allowed: [], status: "pending", note: null, created_at: 500, decided_at: null,
  };
  t.mock.method(hub, "messages", async () => []);
  t.mock.method(hub, "tasks", async () => [{ id: 1, message_id: null, created_at: 400, tasks: [task] }]);
  await renderChat(t, { permissions: [permission] });
  const card = document.querySelector('[data-permission-id="9"]');
  const focused = t.mock.method(card, "focus", () => {});

  await act(async () => taskRow(1).querySelector(".task-status .task-link").click());
  assert.equal(focused.mock.callCount(), 1);
});

test("a dependency wait opens a blocking task that is scrolled out of a long chat", async (t) => {
  const history = longHistory();
  const blocked = waitingTask(2, {
    state: "waiting_dep", waiting_for: "Design",
    wait: { kind: "dependencies", tasks: [{ id: 1, label: "Design", title: "Draw it" }] },
  });
  t.mock.method(hub, "messages", async (_code, after) => history.filter((m) => m.id > after));
  t.mock.method(hub, "tasks", async () => [
    { id: 1, message_id: null, created_at: 0, tasks: [waitingTask(1, { label: "Design" })] },
    { id: 2, message_id: null, created_at: 2000, tasks: [blocked] },
  ]);
  await renderChat(t);
  // Far past the end: rows not measured yet have an estimated height.
  await scrollTo(200_000);
  assert.ok(taskRow(2), `mounted rows: ${rowNumbers()}`);
  assert.equal(taskRow(1), null, "the blocking task starts unmounted");

  await act(async () => taskRow(2).querySelector(".task-status .task-link").click());
  assert.equal(taskRow(1).open, true);
});

/** Dispatches a keydown and returns the event, to read whether the app took the key. */
async function pressKey(element, key, fields = {}) {
  const event = new window.Event("keydown", { bubbles: true, cancelable: true });
  Object.assign(event, { key, ...fields });
  await act(async () => element.dispatchEvent(event));
  return event;
}
const clickElement = (element) => act(async () => element.dispatchEvent(new window.Event("click", { bubbles: true })));

/** linkedom keeps no focus or selection; record focus calls and run frames at once. */
function trackFocus(t) {
  const focused = [];
  window.HTMLElement.prototype.focus = function focus() {
    focused.push(this);
  };
  window.HTMLElement.prototype.setSelectionRange = () => {};
  const frame = globalThis.requestAnimationFrame;
  globalThis.requestAnimationFrame = (callback) => callback();
  t.after(() => {
    delete window.HTMLElement.prototype.focus;
    delete window.HTMLElement.prototype.setSelectionRange;
    globalThis.requestAnimationFrame = frame;
  });
  return focused;
}

/** linkedom lacks the native dialog API. */
function stubDialog(t) {
  const create = document.createElement.bind(document);
  t.mock.method(document, "createElement", (name, ...args) => {
    const element = create(name, ...args);
    if (name === "dialog") element.showModal = () => element.setAttribute("open", "");
    return element;
  });
}

test("Enter sends the message, while Shift+Enter, composing and an empty message do not", async (t) => {
  t.mock.method(hub, "messages", async () => []);
  const say = t.mock.method(hub, "say", async () => ({}));
  await renderChat(t);

  await typeMessage("   ");
  assert.equal(sendButton().disabled, true);
  assert.equal((await pressKey(messageBox(), "Enter")).defaultPrevented, true);
  await typeMessage(" hello ");
  assert.equal(sendButton().disabled, false);
  assert.equal((await pressKey(messageBox(), "Enter", { shiftKey: true })).defaultPrevented, false);
  assert.equal((await pressKey(messageBox(), "Enter", { isComposing: true })).defaultPrevented, false);
  assert.equal((await pressKey(messageBox(), "a")).defaultPrevented, false);
  assert.equal(say.mock.callCount(), 0);

  assert.equal((await pressKey(messageBox(), "Enter")).defaultPrevented, true);
  assert.deepEqual(say.mock.calls[0].arguments, ["demo", "hello", []]);
  assert.equal(messageBox().value, "");
});

test("a send error can be dismissed, and focus goes back to the message box", async (t) => {
  const focused = trackFocus(t);
  t.mock.method(hub, "messages", async () => []);
  t.mock.method(hub, "say", async () => { throw new Error("Hub is down"); });
  await renderChat(t);

  await typeMessage("hello");
  await submit();
  const alert = document.querySelector('.composer [role="alert"]');
  assert.equal(alert.textContent, "Error: Hub is down ");
  assert.equal(alert.getAttribute("style"), "margin:0 0 6px");

  await clickElement(document.querySelector('[aria-label="Dismiss error"]'));
  // Compare first: a failed `assert.equal` prints the element with its whole DOM and React tree, which exhausts memory.
  assert.ok(document.querySelector('[aria-label="Dismiss error"]') === null, "the send error is dismissed");
  assert.equal(focused.at(-1), messageBox());
});

test("the permission mode hints under the box, and a mode being saved holds the message", async (t) => {
  t.mock.method(hub, "messages", async () => []);
  const say = t.mock.method(hub, "say", async () => ({}));
  let saving = false;
  const mode = (change) => ({
    value: "auto", disabled: false, saving: false, working: false, error: null,
    onSelect() {}, onGrantFullAccess() {}, isSaving: () => saving, ...change,
  });
  const { render } = await renderChat(t, { permissionMode: mode({}) });
  const hint = () => document.querySelector(".composer-hint");
  assert.equal(hint(), null);

  await render({ permissionMode: mode({ working: true }) });
  assert.equal(hint().textContent, "Permission mode changes apply to the next turn.");
  assert.equal(hint().getAttribute("role"), null);
  await render({ permissionMode: mode({ working: true, error: "Could not save" }) });
  assert.equal(document.querySelectorAll(".composer-hint").length, 1);
  assert.equal(hint().textContent, "Could not save");
  assert.equal(hint().className, "composer-hint err");
  assert.equal(hint().getAttribute("role"), "alert");

  await typeMessage("hello");
  await render({ permissionMode: mode({ saving: true }) });
  assert.equal(sendButton().disabled, true);
  saving = true;
  await submit();
  assert.equal(say.mock.callCount(), 0);
  assert.equal(messageBox().value, "hello");
});

test("the attach menu closes with Escape and before either choice", async (t) => {
  const focused = trackFocus(t);
  stubDialog(t);
  t.mock.method(hub, "messages", async () => []);
  t.mock.method(hub, "projectFiles", async () => ({ entries: [], truncated: false }));
  const { render } = await renderChat(t);
  const menu = () => document.querySelector(".project-attach-menu");
  const project = () => button("From project folder");

  assert.equal(project().disabled, true);
  assert.equal(document.getElementById(project().getAttribute("aria-describedby")).textContent,
    "Set a project folder for this room to link files.");

  menu().open = false;
  await pressKey(menu(), "Escape");
  assert.equal(focused.length, 0, "a closed menu leaves Escape alone");
  menu().open = true;
  await pressKey(menu(), "Enter");
  assert.equal(menu().open, true);
  await pressKey(menu(), "Escape");
  assert.equal(menu().open, false);
  assert.equal(focused.at(-1), messageBox());

  let chosen = 0;
  document.querySelector('input[type="file"]').click = () => { chosen += 1; };
  menu().open = true;
  await clickElement(button("From this computer"));
  assert.equal(menu().open, false);
  assert.equal(chosen, 1);

  await render({ hasFolder: true });
  assert.equal(project().disabled, false);
  assert.equal(project().getAttribute("aria-describedby"), null);
  assert.doesNotMatch(text(), /Set a project folder/);
  menu().open = true;
  await clickElement(project());
  assert.equal(menu().open, false);
  assert.ok(document.querySelector("dialog.project-picker"));
  await clickElement(document.querySelector('dialog [aria-label="Close"]'));
  assert.equal(document.querySelector("dialog.project-picker"), null);
  assert.equal(focused.at(-1), messageBox());
});

test("a sensitive project file is linked only after it is confirmed", async (t) => {
  trackFocus(t);
  stubDialog(t);
  t.mock.method(hub, "messages", async () => []);
  const entry = (name, sensitive) => ({ path: name, name, dir: false, bytes: 2, sensitive });
  t.mock.method(hub, "projectFiles", async () => ({ entries: [entry(".env", true), entry("a.md", false)], truncated: false }));
  const link = t.mock.method(hub, "linkFile", async (_code, path) => ({ id: path === "a.md" ? 1 : 2, linked: true }));
  await renderChat(t, { hasFolder: true });
  const row = (name) => document.querySelector(`[data-project-row] [title="${name}"]`).closest("button");
  const pick = async () => {
    await clickElement(button("From project folder"));
    await act(async () => new Promise((resolve) => setTimeout(resolve, 0)));
    await clickElement(row(".env"));
    await clickElement(row("a.md"));
    await clickElement(button("Add files"));
  };
  const confirmation = () => document.querySelector('dialog[aria-labelledby="sensitive-files-title"]');

  await pick();
  assert.equal(document.querySelector('[aria-labelledby="project-picker-title"]'), null);
  assert.equal(confirmation().querySelector("h2").textContent, "Link sensitive file?");
  assert.deepEqual(Array.from(confirmation().querySelectorAll("li"), (item) => item.textContent), [".env"]);
  await clickElement(button("Cancel"));
  assert.equal(confirmation(), null);
  assert.equal(link.mock.callCount(), 0);

  await pick();
  await clickElement(button("Link files"));
  assert.equal(confirmation(), null);
  assert.deepEqual(link.mock.calls.map((call) => call.arguments), [["demo", ".env", true], ["demo", "a.md", true]]);
});

const mentionMembers = ["Claude", "Claude 2"].map((label, i) => ({
  id: i + 1, label, app: "claude_code", status: "active", labels: [],
}));
const options = () => Array.from(document.querySelectorAll('.suggest-bar [role="option"]'));
const selected = () => options().map((option) => option.getAttribute("aria-selected") === "true");

test("the mention list is driven by the arrows, Enter and Tab without sending", async (t) => {
  trackFocus(t);
  t.mock.method(hub, "messages", async () => []);
  const say = t.mock.method(hub, "say", async () => ({}));
  await renderChat(t, { members: mentionMembers });

  await typeMessage("ask @cl");
  assert.deepEqual(selected(), [true, false]);
  for (const [key, expected] of [["ArrowDown", [false, true]], ["ArrowDown", [true, false]], ["ArrowUp", [false, true]]]) {
    assert.equal((await pressKey(messageBox(), key)).defaultPrevented, true, key);
    assert.deepEqual(selected(), expected);
  }
  assert.equal((await pressKey(messageBox(), "Enter", { shiftKey: true })).defaultPrevented, false);
  assert.equal((await pressKey(messageBox(), "ArrowDown", { isComposing: true })).defaultPrevented, false);
  assert.equal((await pressKey(messageBox(), "ArrowLeft")).defaultPrevented, false);
  assert.equal(messageBox().value, "ask @cl");
  assert.equal((await pressKey(messageBox(), "Enter")).defaultPrevented, true);
  assert.equal(messageBox().value, "ask @Claude2 ");
  assert.equal(options().length, 0);

  await typeMessage("@cl");
  assert.deepEqual(selected(), [true, false], "typing starts at the first match again");
  assert.equal((await pressKey(messageBox(), "Tab")).defaultPrevented, true);
  assert.equal(messageBox().value, "@Claude ");
  assert.equal(say.mock.callCount(), 0);
});

test("Escape hides the mention list until the caret leaves that mention", async (t) => {
  trackFocus(t);
  t.mock.method(hub, "messages", async () => []);
  const say = t.mock.method(hub, "say", async () => ({}));
  await renderChat(t, { members: mentionMembers });

  await typeMessage("@cl");
  assert.equal((await pressKey(messageBox(), "Escape")).defaultPrevented, true);
  assert.equal(options().length, 0);
  assert.equal((await pressKey(messageBox(), "ArrowDown")).defaultPrevented, false);
  await typeMessage("@cla");
  assert.equal(options().length, 0, "the same mention stays dismissed");

  await typeMessage("hi ");
  await typeMessage("@cla");
  assert.equal(options().length, 2);
  await pressKey(messageBox(), "Escape");
  await pressKey(messageBox(), "Enter");
  assert.deepEqual(say.mock.calls[0].arguments, ["demo", "@cla", []]);
});

test("project files and Browse follow the members in the mention list", async (t) => {
  trackFocus(t);
  stubDialog(t);
  t.mock.method(hub, "messages", async () => []);
  const entry = (path, dir = false) => ({ path, name: path.split("/").at(-1), dir, bytes: 2 });
  const read = t.mock.method(hub, "projectFiles", async () => ({
    entries: [entry("docs", true), entry("docs/claims.md"), entry("src/class.ts")], truncated: false,
  }));
  const link = t.mock.method(hub, "linkFile", async () => ({ id: 1, linked: true }));
  await renderChat(t, { members: mentionMembers, hasFolder: true });
  const lookup = () => act(async () => new Promise((resolve) => setTimeout(resolve, 200)));
  const names = () => options().map((option) => option.querySelector("b")?.textContent ?? option.textContent);

  await typeMessage("@");
  await lookup();
  assert.equal(read.mock.callCount(), 0, "nothing is searched before a query");
  assert.deepEqual(names(), ["@Claude", "@Claude 2", "Browse project folder…"]);

  await typeMessage("see @cla");
  await lookup();
  assert.deepEqual(read.mock.calls[0].arguments, ["demo", "", "cla", false]);
  assert.deepEqual(names(), ["@Claude", "@Claude 2", "claims.md", "class.ts", "Browse project folder…"]);

  await pressKey(messageBox(), "ArrowUp");
  assert.deepEqual(selected(), [false, false, false, false, true]);
  await pressKey(messageBox(), "Enter");
  assert.ok(document.querySelector("dialog.project-picker"));
  assert.equal(options().length, 0, "the picker dismisses the mention list");
  await clickElement(document.querySelector('dialog [aria-label="Close"]'));

  await typeMessage("");
  await typeMessage("see @cla");
  await lookup();
  await clickElement(options()[3]);
  assert.equal(messageBox().value, "see @class.ts ");
  assert.equal(link.mock.calls[0].arguments[1], "src/class.ts");
});

test("the mention list holds at most five files, and a room without a folder searches none", async (t) => {
  trackFocus(t);
  t.mock.method(hub, "messages", async () => []);
  const entries = Array.from({ length: 7 }, (_, i) => ({ path: `c${i}.md`, name: `c${i}.md`, dir: false, bytes: 2 }));
  const read = t.mock.method(hub, "projectFiles", async () => ({ entries, truncated: false }));
  const { render } = await renderChat(t, { members: mentionMembers });
  const lookup = () => act(async () => new Promise((resolve) => setTimeout(resolve, 200)));

  await typeMessage("@c");
  await lookup();
  assert.equal(read.mock.callCount(), 0);
  assert.equal(options().length, 2);

  await render({ hasFolder: true });
  await lookup();
  assert.equal(options().length, 2 + 5 + 1);

  await typeMessage("@zz");
  await lookup();
  assert.equal(options().length, 5 + 1, "files and Browse stay when no member matches");
});
