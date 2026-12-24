import assert from "node:assert/strict";
import { after, before, test } from "node:test";
import { parseHTML } from "linkedom";
import { act, createElement } from "react";
import { createServer } from "vite";

const { window, document } = parseHTML("<html><body><div id='root'></div></body></html>");
const globals = { window, document, IS_REACT_ACT_ENVIRONMENT: true };
const previous = new Map();
let server, QueuedMessages, createRoot;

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
  ({ default: QueuedMessages } = await server.ssrLoadModule("/src/components/workspace/chat/QueuedMessages.tsx"));
  ({ createRoot } = await import("react-dom/client"));
});

after(async () => {
  await server?.close();
  for (const [name, descriptor] of previous) {
    if (descriptor) Object.defineProperty(globalThis, name, descriptor);
    else delete globalThis[name];
  }
});

test("offers Send now only where the Hub does, and shows a run in progress", async () => {
  const request = { member_id: 1, label: "Claude", reason: "busy", preview: "status?", send_now: true, answering: false };
  const groups = new Map([
    [9, [{ ...request, message_id: 9 }]],
    [10, [{ ...request, message_id: 10, send_now: false, answering: true }]],
    [11, [{ ...request, message_id: 11, send_now: false, reason: "quota" }]],
  ]);
  const sent = [];
  const root = createRoot(document.getElementById("root"));
  await act(async () => root.render(createElement(QueuedMessages, {
    groups, messages: new Map(), files: [], onOpenFile: () => {}, onOpenPath: () => {},
    onSendNow: async (asked) => { sent.push(asked.message_id); },
  })));

  const buttons = [...document.querySelectorAll(".queued-message-status button")];
  assert.deepEqual(buttons.map((b) => [b.textContent, b.hasAttribute("disabled")]),
    [["Send now", false], ["Answering…", true]]);

  await act(async () => { buttons[0].click(); });
  assert.deepEqual(sent, [9]);
  await act(async () => root.unmount());
});

test("offers a worktree only for a wait on another room, and sends nothing", async () => {
  const request = { member_id: 1, label: "Claude", reason: "busy", preview: "fix it", send_now: false, answering: false };
  const groups = new Map([
    [9, [{ ...request, message_id: 9, blocked_room: "Checkout" }]],
    [10, [{ ...request, message_id: 10, blocked_room: null }]],
    [11, [{ ...request, message_id: 11, reason: "quota", blocked_room: "Checkout" }]],
  ]);
  const sent = [];
  let opened = 0;
  const root = createRoot(document.getElementById("root"));
  const render = (onOpenWorktree) => act(async () => root.render(createElement(QueuedMessages, {
    groups, messages: new Map(), files: [], onOpenFile: () => {}, onOpenPath: () => {},
    onSendNow: async (asked) => { sent.push(asked.message_id); }, onOpenWorktree,
  })));
  const offers = () => [...document.querySelectorAll("button")]
    .filter((b) => b.textContent === "Open a room in a new worktree");

  await render(() => { opened += 1; });
  assert.match(document.getElementById("root").textContent, /Another agent is editing in Checkout/);
  assert.equal(offers().length, 1);
  await act(async () => { offers()[0].click(); });
  assert.deepEqual([opened, sent], [1, []]);

  await render(undefined);
  assert.equal(offers().length, 0);
  await act(async () => root.unmount());
});
