// The question panel above the message box, driven through Chat. Run: npm test.
import assert from "node:assert/strict";
import { after, before, beforeEach, test } from "node:test";
import { notifyManager, QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { parseHTML } from "linkedom";
import { act, createElement } from "react";
import { createServer } from "vite";

const { window, document } = parseHTML("<html><body><div id='root'></div></body></html>");
document.oninput = null;
window.HTMLElement.prototype.scrollIntoView = () => {};
// linkedom keeps no focus, so record the calls and let a test say where focus is.
const focused = [];
let active = null;
function recordFocus(element) {
  focused.push(element);
  active = element;
}
window.HTMLElement.prototype.focus = function focus() {
  recordFocus(this);
};
Object.defineProperty(document, "activeElement", { configurable: true, get: () => active });
Object.defineProperties(window.HTMLElement.prototype, {
  offsetHeight: { configurable: true, get: () => 40 },
  offsetWidth: { configurable: true, get: () => 600 },
  clientWidth: { configurable: true, get: () => 600 },
  clientHeight: { configurable: true, get: () => 800 },
});
const storage = new Map();
const globals = {
  window, document, IS_REACT_ACT_ENVIRONMENT: true,
  ResizeObserver: class { observe() {} unobserve() {} disconnect() {} },
  localStorage: { getItem: () => null, setItem() {}, removeItem() {} },
  sessionStorage: {
    getItem: (key) => storage.get(key) ?? null,
    setItem: (key, value) => storage.set(key, value),
  },
};
const previous = new Map();
let server, Chat, hub, createRoot;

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

beforeEach(() => {
  storage.clear();
  focused.length = 0;
  active = null;
});

const TABLE = [
  "| Option | Impact | Recommendation |",
  "|---|---|---|",
  "| Redact long values | Short values stay visible | Recommended |",
  "| Keep every value | Safest for secrets | |",
].join("\n");
const WITH_CHOICES = `ASK May I change the rule?\n\n${TABLE}`;

const member = (id, label) => ({
  id, label, app: "claude_code", status: "active", launched: true, model: null, effort: null,
  wake_error: null, writer: true, master: id === 1, labels: [], activity: null,
});
const MEMBERS = [member(1, "Claude"), member(2, "Claude 2")];

const waiting = (id, memberId, ask) => ({
  id, member_id: memberId, provider: MEMBERS[memberId - 1].label, label: "Code", title: `Task ${id}`,
  state: "needs_user", waiting_for: null, wait: { kind: "user", question: "Short note", ask },
  can_request_review: false, note: "Short note", run_seconds: 0, tool_count: 0, steps: [], tools: [],
});

async function renderChat(t, tasks) {
  t.mock.method(hub, "messages", async () => []);
  t.mock.method(hub, "tasks", async () => [{ id: 1, message_id: null, created_at: 1, tasks }]);
  const say = t.mock.method(hub, "say", async () => ({ id: 9 }));
  const events = [];
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  const root = createRoot(document.getElementById("root"));
  t.after(async () => {
    await act(async () => root.unmount());
    client.clear();
  });
  const render = (code = "demo") => act(async () => root.render(createElement(QueryClientProvider, { client },
    createElement(Chat, {
      key: code, code, members: MEMBERS, files: [], permissions: [],
      onPermissionDecided: async () => true, onChatEvent: (event) => events.push(event),
      onOpenFile() {}, onOpenPath() {},
    }))));
  await render();
  return { say, events, render };
}

const panel = () => document.querySelector(".qp");
const choices = () => Array.from(panel().querySelectorAll('[role="radio"]'));
const checked = () => choices().map((choice) => choice.getAttribute("aria-checked"));
const input = () => panel().querySelector(".qp-input");
const sendButton = () => panel().querySelector(".qp-send");
const labelled = (name) => panel().querySelector(`[aria-label="${name}"]`);
const click = (element) => act(async () => element.dispatchEvent(new window.Event("click", { bubbles: true })));

async function press(element, key, fields = {}) {
  const event = new window.Event("keydown", { bubbles: true, cancelable: true });
  Object.assign(event, { key, ...fields });
  await act(async () => element.dispatchEvent(event));
  return event;
}

async function type(element, value) {
  element.type = "text";
  Object.getOwnPropertyDescriptor(Object.getPrototypeOf(element), "value").set.call(element, value);
  await act(async () => element.dispatchEvent(new window.Event("input", { bubbles: true })));
}

async function openTask(id) {
  await act(async () => {
    const row = document.querySelector(`[data-task-id="${id}"]`);
    row.open = true;
    row.dispatchEvent(new window.Event("toggle"));
  });
}

test("offers the table as choices without sending on a click or taking focus", async (t) => {
  const { say } = await renderChat(t, [waiting(3, 1, { text: WITH_CHOICES, message_id: 5 })]);

  assert.equal(panel().querySelector(".qp-body").textContent.trim(), "May I change the rule?");
  assert.equal(panel().querySelector("table"), null);
  assert.match(panel().querySelector(".qp-head").textContent, /Claude · Code.*#3: Task 3/);
  assert.equal(choices().length, 2);
  assert.match(choices()[0].textContent, /1Redact long valuesShort values stay visibleRecommended/);
  assert.doesNotMatch(choices()[1].textContent, /Recommended/);
  assert.equal(labelled("Type another answer"), input());
  assert.equal(input().getAttribute("placeholder"), "Type another answer…");
  assert.equal(sendButton().disabled, true);
  assert.equal(labelled("Waiting tasks"), null);
  // The message box stays, and nothing takes focus by appearing.
  assert.ok(document.querySelector("#msg"));
  assert.equal(focused.length, 0);

  await click(choices()[1]);
  assert.deepEqual(checked(), ["false", "true"]);
  assert.equal(sendButton().disabled, false);
  assert.equal(say.mock.callCount(), 0);

  await type(input(), "Something else");
  assert.deepEqual(checked(), ["false", "false"]);
  await click(choices()[0]);
  assert.equal(input().value, "");
});

test("asks for a typed answer when there is no option table", async (t) => {
  await renderChat(t, [waiting(3, 1, { text: "ASK Which server should I use?", message_id: null })]);

  assert.equal(panel().querySelector('[role="radiogroup"]'), null);
  assert.equal(labelled("Type your answer"), input());
  assert.equal(input().getAttribute("placeholder"), "Type your answer…");
  assert.equal(panel().querySelector(".qp-body").textContent.trim(), "Which server should I use?");
});

test("number keys pick a choice and Enter sends only from the answer controls", async (t) => {
  const { say } = await renderChat(t, [waiting(3, 1, { text: WITH_CHOICES, message_id: 5 })]);

  await press(input(), "2");
  assert.deepEqual(checked(), ["false", "false"], "a digit typed into the answer is text");
  await press(panel(), "2");
  assert.deepEqual(checked(), ["false", "true"]);
  assert.equal(focused.at(-1), choices()[1]);

  for (const element of [labelled("Dismiss question"), choices()[0]]) {
    const event = await press(element, "Enter");
    assert.equal(event.defaultPrevented, false, "the control keeps its own action");
  }
  await press(input(), "Enter", { isComposing: true });
  await press(choices()[1], "Enter", { repeat: true });
  // Keys outside the panel are not handled.
  await press(document.querySelector("#msg"), "1");
  await press(document.body, "Escape");
  assert.deepEqual(checked(), ["false", "true"]);
  assert.equal(say.mock.callCount(), 0);

  await press(choices()[1], "Enter");
  assert.deepEqual(say.mock.calls[0].arguments, ["demo", "@Claude Keep every value"]);
});

test("a choice number typed as the answer picks that choice", async (t) => {
  const { say } = await renderChat(t, [waiting(3, 1, { text: WITH_CHOICES, message_id: 5 })]);

  await type(input(), " 2 ");
  assert.deepEqual(checked(), ["false", "true"]);
  assert.equal(input().value, " 2 ");
  await press(input(), "Enter");
  assert.deepEqual(say.mock.calls[0].arguments, ["demo", "@Claude Keep every value"]);
});

for (const [name, text, typed] of [
  ["words that start with a number", WITH_CHOICES, "2 weeks"],
  ["more than one digit", WITH_CHOICES, "12"],
  ["a number past the last choice", WITH_CHOICES, "5"],
  ["a number when there are no choices", "ASK How many weeks?", "2"],
]) {
  test(`sends ${name} as typed`, async (t) => {
    const { say } = await renderChat(t, [waiting(3, 1, { text, message_id: 5 })]);

    await type(input(), typed);
    assert.equal(checked().includes("true"), false);
    await press(input(), "Enter");
    assert.deepEqual(say.mock.calls[0].arguments, ["demo", `@Claude ${typed}`]);
  });
}

test("sends the typed answer once and leaves the message draft alone", async (t) => {
  const { say, events } = await renderChat(t, [waiting(3, 2, { text: WITH_CHOICES, message_id: 5 })]);
  const post = Promise.withResolvers();
  say.mock.mockImplementation(() => post.promise);
  const draft = document.querySelector("#msg");
  await type(draft, "half a message");

  await type(input(), "  Use eight bytes  ");
  active = input();
  await press(input(), "Enter");
  assert.match(sendButton().textContent, /Sending…/);
  for (const control of [input(), sendButton(), labelled("Dismiss question"), ...choices()]) {
    assert.equal(control.disabled, true);
  }
  await press(input(), "Enter");
  await press(panel(), "Escape");
  assert.equal(say.mock.callCount(), 1);
  // A label with a space is mentioned without it, as the Hub compares names.
  assert.deepEqual(say.mock.calls[0].arguments, ["demo", "@Claude2 Use eight bytes"]);

  await act(async () => post.resolve({ id: 9 }));
  assert.equal(panel(), null);
  assert.deepEqual(events, [{ kind: "messageSent", hasAttachments: false }]);
  assert.equal(draft.value, "half a message");
  assert.equal(focused.at(-1), draft);
});

test("keeps the answer and shows an alert when sending fails", async (t) => {
  const { say, events } = await renderChat(t, [waiting(3, 1, { text: WITH_CHOICES, message_id: 5 })]);
  say.mock.mockImplementation(async () => { throw new Error("Hub disconnected"); });

  await type(input(), "Use eight bytes");
  await click(sendButton());

  assert.match(panel().querySelector('[role="alert"]').textContent, /Hub disconnected/);
  assert.equal(input().value, "Use eight bytes");
  assert.equal(sendButton().disabled, false);
  assert.equal(sendButton().textContent, "Send");
  assert.deepEqual(events, []);
});

test("keeps the answers of two waiting tasks apart", async (t) => {
  const { say } = await renderChat(t, [
    waiting(3, 1, { text: WITH_CHOICES, message_id: 5 }),
    waiting(4, 2, { text: WITH_CHOICES, message_id: 6 }),
  ]);
  const count = () => panel().querySelector(".qp-pager-count").textContent;
  assert.equal(count(), "1 of 2");
  await click(choices()[0]);
  assert.equal(labelled("Previous waiting task").getAttribute("aria-disabled"), "true");
  assert.equal((await press(labelled("Next waiting task"), "Enter")).defaultPrevented, false);

  await click(labelled("Next waiting task"));
  assert.equal(count(), "2 of 2");
  assert.match(panel().querySelector(".qp-task").textContent, /#4: Task 4/);
  assert.deepEqual(checked(), ["false", "false"]);
  await type(input(), "For the second task");

  await click(labelled("Previous waiting task"));
  assert.deepEqual(checked(), ["true", "false"]);
  assert.equal(input().value, "");

  await click(labelled("Next waiting task"));
  assert.equal(input().value, "For the second task");
  await click(sendButton());
  assert.deepEqual(say.mock.calls[0].arguments, ["demo", "@Claude2 For the second task"]);
  assert.match(panel().querySelector(".qp-task").textContent, /#3: Task 3/);
  assert.deepEqual(checked(), ["true", "false"]);
});

test("a dismissed question stays hidden until Show question brings it back", async (t) => {
  const { render, say } = await renderChat(t, [waiting(3, 1, { text: WITH_CHOICES, message_id: 5 })]);
  await openTask(3);
  const card = () => document.querySelector('[data-task-id="3"] .task-detail');
  assert.match(card().textContent, /You need to answer\. Show question/);
  assert.doesNotMatch(card().textContent, /Short note/);
  const show = () => card().querySelector("[data-show-question]");
  await type(input(), "Not yet sent");

  active = input();
  await press(input(), "Escape");
  assert.equal(panel(), null);
  assert.equal(focused.at(-1), show());

  // Another room and back: the question stays dismissed.
  await render("other");
  await render("demo");
  assert.equal(panel(), null);

  await openTask(3);
  await click(show());
  assert.equal(focused.at(-1), choices()[0]);
  assert.equal(say.mock.callCount(), 0);
});

test("a gate or review wait has no question panel", async (t) => {
  await renderChat(t, [waiting(3, 1, null)]);

  assert.equal(panel(), null);
  await openTask(3);
  const card = document.querySelector('[data-task-id="3"] .task-detail');
  assert.match(card.textContent, /You need to answer\. Short note/);
  assert.equal(card.querySelector("[data-show-question]"), null);
});

const bothWaiting = () => [
  waiting(3, 1, { text: WITH_CHOICES, message_id: 5 }),
  waiting(4, 2, { text: WITH_CHOICES, message_id: 6 }),
];

test("modified keys, Shift+Enter and keys from a dialog are left alone", async (t) => {
  const { say } = await renderChat(t, [waiting(3, 1, { text: WITH_CHOICES, message_id: 5 })]);
  await click(choices()[0]);
  const dialog = document.createElement("dialog");
  const inner = document.createElement("button");
  dialog.append(inner);
  panel().append(dialog);
  t.after(() => dialog.remove());

  for (const [element, key, fields] of [
    [panel(), "2", { ctrlKey: true }],
    [panel(), "2", { metaKey: true }],
    [panel(), "2", { altKey: true }],
    [panel(), "Escape", { ctrlKey: true }],
    [input(), "Enter", { shiftKey: true }],
    [input(), "Enter", { metaKey: true }],
    [inner, "Escape", {}],
    [inner, "2", {}],
    [panel(), "0", {}],
    [panel(), "3", {}],
    [panel(), "Enter", {}],
    [input(), "1", {}],
  ]) {
    const event = await press(element, key, fields);
    assert.equal(event.defaultPrevented, false, `${key} ${JSON.stringify(fields)}`);
  }
  assert.deepEqual(checked(), ["true", "false"]);
  assert.equal(say.mock.callCount(), 0);

  // A held Enter is taken from the control but does not send again.
  assert.equal((await press(input(), "Enter", { repeat: true })).defaultPrevented, true);
  assert.equal(say.mock.callCount(), 0);
});

test("Escape stays inside the panel, and digits wait while an answer is being sent", async (t) => {
  const { say } = await renderChat(t, [waiting(3, 1, { text: WITH_CHOICES, message_id: 5 })]);
  say.mock.mockImplementation(() => new Promise(() => {}));
  const outside = [];
  const listen = (event) => outside.push(event.key);
  document.addEventListener("keydown", listen);
  t.after(() => document.removeEventListener("keydown", listen));

  await type(input(), "Later");
  await click(sendButton());
  assert.equal((await press(panel(), "1")).defaultPrevented, false);
  const escape = await press(panel(), "Escape");
  assert.equal(escape.defaultPrevented, true);
  assert.ok(panel(), "a question being answered is not dismissed");
  assert.deepEqual(outside, ["1"]);
  assert.deepEqual(checked(), ["false", "false"]);
});

test("a failed send focuses the answer again and keeps it until it is edited", async (t) => {
  const { say } = await renderChat(t, [waiting(3, 1, { text: WITH_CHOICES, message_id: 5 })]);
  say.mock.mockImplementation(async () => { throw new Error("Hub disconnected"); });

  await click(choices()[1]);
  active = choices()[1];
  await press(choices()[1], "Enter");
  assert.equal(focused.at(-1), choices()[1]);
  assert.equal(input().getAttribute("aria-invalid"), "true");
  assert.equal(input().className, "qp-input is-err");
  assert.equal(panel().getAttribute("aria-busy"), "false");

  // Clearing the field keeps the picked choice and drops the error.
  await type(input(), "   ");
  assert.equal(panel().querySelector('[role="alert"]'), null);
  assert.equal(input().className, "qp-input");
  assert.equal(input().getAttribute("aria-invalid"), "false");
  assert.deepEqual(checked(), ["false", "true"]);
  assert.equal(sendButton().disabled, false);
});

test("focus is not taken back from a user who moved on while sending", async (t) => {
  const { say } = await renderChat(t, bothWaiting());
  const post = Promise.withResolvers();
  say.mock.mockImplementation(() => post.promise);

  await type(input(), "Yes");
  active = input();
  await press(input(), "Enter");
  active = document.querySelector("#msg");
  focused.length = 0;
  await act(async () => post.resolve({ id: 9 }));

  assert.match(panel().querySelector(".qp-task").textContent, /#4: Task 4/);
  assert.equal(focused.length, 0);
});

test("after an answer or a dismissal the focus stays on the panel for the next question", async (t) => {
  await renderChat(t, bothWaiting());

  await type(input(), "Yes");
  active = input();
  await press(input(), "Enter");
  assert.equal(focused.at(-1), panel());
  assert.match(panel().querySelector(".qp-task").textContent, /#4: Task 4/);
});

test("the dismiss button moves focus on only when the panel had it", async (t) => {
  await renderChat(t, bothWaiting());

  await click(labelled("Dismiss question"));
  assert.equal(focused.length, 0);
  assert.match(panel().querySelector(".qp-task").textContent, /#4: Task 4/);

  active = labelled("Dismiss question");
  await click(labelled("Dismiss question"));
  assert.equal(panel(), null);
  assert.equal(focused.length, 1, "focus goes back to the task");
});

test("the pager stops at both ends and the key hints follow the choices", async (t) => {
  await renderChat(t, [
    waiting(3, 1, { text: WITH_CHOICES, message_id: 5 }),
    waiting(4, 2, { text: "ASK How many weeks?", message_id: 6 }),
  ]);
  const count = () => panel().querySelector(".qp-pager-count").textContent;
  const hints = () => Array.from(panel().querySelector(".qp-keys").children, (hint) => hint.textContent);

  assert.deepEqual(hints(), ["1–2 pick a choice", "Enter send", "Esc dismiss"]);
  await click(labelled("Previous waiting task"));
  assert.equal(count(), "1 of 2");
  await click(labelled("Next waiting task"));
  await click(labelled("Next waiting task"));
  assert.equal(count(), "2 of 2");
  assert.equal(labelled("Next waiting task").getAttribute("aria-disabled"), "true");
  assert.deepEqual(hints(), ["Enter send", "Esc dismiss"]);
});
