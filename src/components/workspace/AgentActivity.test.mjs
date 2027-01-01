// Locks the progress card and tool line of a working agent. Run: npm test.
import assert from "node:assert/strict";
import { after, before, test } from "node:test";
import { parseHTML } from "linkedom";
import { act, createElement } from "react";
import { createServer } from "vite";

const { window, document } = parseHTML("<html><body><div id='root'></div></body></html>");
const globals = { window, document, IS_REACT_ACT_ENVIRONMENT: true };
const previous = new Map();
let server, AgentActivity, createRoot;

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
  ({ default: AgentActivity } = await server.ssrLoadModule("/src/components/workspace/AgentActivity.tsx"));
  ({ createRoot } = await import("react-dom/client"));
});

after(async () => {
  await server?.close();
  for (const [name, descriptor] of previous) {
    if (descriptor) Object.defineProperty(globalThis, name, descriptor);
    else delete globalThis[name];
  }
});

async function mount(t, activity) {
  const root = createRoot(document.getElementById("root"));
  t.after(() => act(async () => root.unmount()));
  const render = (next) => act(async () => root.render(createElement(AgentActivity, {
    member: { id: 3, label: "Code", activity: next },
  })));
  await render(activity);
  return render;
}

const find = (selector) => document.querySelector(selector);
const click = () => act(async () => find(".act-line").click());
const call = (detail, extra = {}) => ({ tool: "Read", detail, title: null, seconds: 0, ...extra });
const activity = (fields = {}) => ({ started_at: 40, steps: [], recent: [], current: null, ...fields });

test("an agent without activity is only said to be working", async (t) => {
  await mount(t, null);
  assert.equal(document.getElementById("root").innerHTML, '<div role="status" class="event">Code is working…</div>');
});

test("the line names the agent until a step list does, and shows the running tool", async (t) => {
  t.mock.method(Date, "now", () => 100_000);
  const render = await mount(t, activity());
  assert.equal(find(".sr[role=status]").textContent, "Code is working…");
  assert.equal(find(".act-card"), null);
  assert.equal(find(".act-who").textContent, "Code");
  assert.equal(find(".act-tool").textContent, "Thinking…");
  assert.equal(find(".act-detail"), null);
  assert.equal(find(".act-time").textContent, "1m 00s");

  await render(activity({
    steps: [{ title: "Read it", status: "done" }, { title: "Fix it", status: "in_progress" }, { title: "Test", status: "pending" }],
    current: { ...call("a.ts"), started_at: 95 },
  }));
  assert.equal(find(".act-card").getAttribute("aria-label"), "Code progress");
  assert.equal(find(".act-name").textContent, "Code");
  assert.deepEqual(Array.from(document.querySelectorAll(".act-step"), (li) => [li.className, li.textContent]), [
    ["act-step is-done", "Done: Read it"],
    ["act-step is-in_progress", "In progress: Fix it"],
    ["act-step is-pending", "Pending: Test"],
  ]);
  assert.equal(find(".act-who"), null);
  assert.equal(find(".act-tool").textContent, "Running Read");
  assert.equal(find(".act-detail").textContent, "a.ts");
  assert.equal(find(".act-time").textContent, "5s", "a new tool gets a new clock");

  await render(activity({ current: { tool: "Wait", detail: "", title: null, started_at: 95 } }));
  assert.equal(find(".act-detail"), null);
});

test("opening the line lists the finished tool calls, with runs counted", async (t) => {
  const render = await mount(t, activity());
  const button = () => find(".act-line");
  assert.equal(button().getAttribute("aria-expanded"), "false");
  assert.equal(button().getAttribute("aria-controls"), null);

  await click();
  assert.equal(button().getAttribute("aria-expanded"), "true");
  assert.equal(button().getAttribute("aria-controls"), "act-recent-3");
  assert.equal(find("#act-recent-3").className, "act-empty small muted");
  assert.equal(find("#act-recent-3").textContent, "No finished tool calls yet.");

  await render(activity({ recent: [call("a.ts", { seconds: 0.5 }), call("a.ts", { seconds: 0.2 }), call("b.ts", { seconds: 4 })] }));
  const list = find("#act-recent-3");
  assert.equal(list.tagName, "UL");
  assert.equal(list.getAttribute("aria-label"), "Recent actions by Code");
  assert.equal(list.getAttribute("tabindex"), "0");
  assert.deepEqual(Array.from(list.querySelectorAll("li"), (li) => [
    li.querySelector(".act-detail").textContent,
    li.querySelector(".act-count")?.textContent,
    li.querySelector(".act-time")?.textContent,
  ]), [["a.ts", "×2", undefined], ["b.ts", undefined, "4s"]]);

  await click();
  assert.equal(find("#act-recent-3"), null);
});

test("the open list follows new calls until the reader scrolls up, and starts at the end again", async (t) => {
  Object.defineProperties(window.HTMLElement.prototype, {
    scrollHeight: { configurable: true, get: () => 500 },
    clientHeight: { configurable: true, get: () => 100 },
  });
  t.after(() => {
    delete window.HTMLElement.prototype.scrollHeight;
    delete window.HTMLElement.prototype.clientHeight;
  });
  const calls = (n) => activity({ recent: Array.from({ length: n }, (_, i) => call(`${i}.ts`)) });
  const render = await mount(t, calls(2));
  const list = () => find(".act-recent");
  const scrollTo = (top) => act(async () => {
    list().scrollTop = top;
    list().dispatchEvent(new window.Event("scroll", { bubbles: true }));
  });

  await click();
  assert.equal(list().scrollTop, 500);
  list().scrollTop = 0;
  await render(calls(3));
  assert.equal(list().scrollTop, 500);

  await scrollTo(100);
  await render(calls(4));
  assert.equal(list().scrollTop, 100);

  // Within 8px of the end counts as the end.
  await scrollTo(393);
  await render(calls(5));
  assert.equal(list().scrollTop, 500);

  await scrollTo(100);
  await click();
  await click();
  assert.equal(list().scrollTop, 500);
});
