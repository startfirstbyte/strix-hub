// Locks what a task row shows, closed and open, and what its buttons do. Run: npm test.
import assert from "node:assert/strict";
import { after, before, test } from "node:test";
import { parseHTML } from "linkedom";
import { act, createElement } from "react";
import { createServer } from "vite";

const { window, document } = parseHTML("<html><body><div id='root'></div></body></html>");
document.oninput = null;
const globals = { window, document, IS_REACT_ACT_ENVIRONMENT: true };
const previous = new Map();
let server, TaskRow, createRoot;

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
  ({ default: TaskRow } = await server.ssrLoadModule("/src/components/workspace/task/TaskRow.tsx"));
  ({ createRoot } = await import("react-dom/client"));
});

after(async () => {
  await server?.close();
  for (const [name, descriptor] of previous) {
    if (descriptor) Object.defineProperty(globalThis, name, descriptor);
    else delete globalThis[name];
  }
});

const task = (fields = {}) => ({
  id: 7, member_id: 1, provider: "claude", label: "Code", title: "Build it", state: "queued", waiting_for: null,
  wait: null, can_request_review: false, note: null, run_seconds: 0, tool_count: 0, steps: [], tools: [], ...fields,
});
const file = { id: 3, name: "plan.md", path: ".strix/files/plan.md", mime: "text/markdown" };
const chat = { id: 11, from: "Claude", kind: "chat", body: "Working on it", created_at: 1 };

async function mount(t, fields, props = {}) {
  const calls = [];
  const root = createRoot(document.getElementById("root"));
  t.after(() => act(async () => root.unmount()));
  const base = {
    members: [], onAction: async (...args) => { calls.push(args); }, onOpenFile: (f) => calls.push(["file", f.name]),
    onOpenPath() {}, onOpenTask() {}, onOpenApproval() {}, onShowQuestion() {},
  };
  const render = (nextFields, nextProps = {}) => act(async () => root.render(createElement(TaskRow, {
    ...base, ...props, ...nextProps, task: task(nextFields),
  })));
  await render(fields);
  return { calls, render };
}

const find = (selector) => document.querySelector(selector);
const all = (selector) => Array.from(document.querySelectorAll(selector));
const toggle = (open) => act(async () => {
  const row = find("details");
  row.open = open;
  row.dispatchEvent(new window.Event("toggle"));
});
const buttons = () => all(".task-acts button").map((b) => b.textContent);
const classes = (selector) => all(selector).map((el) => el.getAttribute("class"));
const parts = (selector) => Array.from(find(selector).children, (el) => el.getAttribute("class"));
const click = async (node) => {
  const event = new window.Event("click", { bubbles: true, cancelable: true });
  await act(async () => node.dispatchEvent(event));
  return event;
};

test("the summary orders tag, title, files, status and retry, on one line or two", async (t) => {
  const row = await mount(t, { state: "done" }, { messages: { chat: [], attachments: [file] } });
  assert.equal(find("details").getAttribute("class"), "task");
  assert.equal(find("details").getAttribute("data-task-id"), "7");
  assert.deepEqual(parts("summary"), ["st st-done", "tag c-claude", "task-title", "task-file", "task-status num", "chev"]);
  assert.equal(find(".tag").textContent, "Claude · Code");

  await row.render({ state: "done" }, { compact: true });
  assert.equal(find("details").getAttribute("class"), "task task-narrow");
  assert.deepEqual(parts("summary"), ["st st-done", "task-l1", "task-l2", "chev"]);
  assert.deepEqual(parts(".task-l1"), ["tag c-claude", "task-status num"]);
  assert.deepEqual(parts(".task-l2"), ["cut", "task-file"]);
  await click(find(".task-file"));
  assert.deepEqual(row.calls, [["file", "plan.md"]]);

  // Files show on the summary only once the task is done.
  await row.render({ state: "running" });
  assert.equal(find(".task-file"), null);
});

test("waiting and cancelled titles are muted, and only stuck tasks offer a retry", async (t) => {
  const row = await mount(t, {});
  for (const [state, title, retry] of [
    ["queued", "task-title", false], ["waiting_dep", "task-title muted", false], ["cancelled", "task-title muted", false],
    ["failed", "task-title", true], ["blocked", "task-title", true],
  ]) {
    await row.render({ state });
    assert.deepEqual(classes("[class^=task-title]"), [title], state);
    assert.equal(find(".task-retry") !== null, retry, state);
  }
  await row.render({ state: "cancelled" }, { compact: true });
  assert.deepEqual(classes("[class^=task-l2]"), ["task-l2 muted"]);

  await row.render({ state: "failed" });
  const event = await click(find(".task-retry"));
  assert.equal(event.defaultPrevented, true, "the retry does not open the task");
  assert.deepEqual(row.calls, [[7, "retry"]]);
});

test("a running task shows the live steps and tools of its agent", async (t) => {
  t.mock.method(Date, "now", () => 100_000);
  const tool = (detail, seconds = 2) => ({ tool: "Read", detail, title: null, seconds });
  const member = {
    id: 1, label: "Builder", app: "claude_code",
    activity: {
      started_at: 40, steps: [{ title: "Live step", status: "in_progress" }],
      recent: [tool("live.ts", 0.5)], current: { tool: "Edit", detail: "now.ts", title: null, started_at: 95 },
    },
  };
  const stored = { steps: [{ title: "Stored", status: "done" }], tools: [tool("old.ts"), tool("old.ts")] };
  const row = await mount(t, { ...stored, state: "running" }, { member });
  await toggle(true);
  const steps = () => all(".task-steps li").map((li) => [li.className, li.querySelector(".st").className, li.textContent]);
  const tools = () => all(".task-tools li").map((li) => [li.className, li.textContent]);
  assert.equal(find(".task-cols").getAttribute("class"), "task-cols");
  assert.deepEqual(all(".task-cols h2").map((h) => h.textContent), ["Steps", "Recent tools"]);
  assert.deepEqual(steps(), [["cur", "st st-run", "Live step"]]);
  assert.deepEqual(tools(), [["", "Readlive.ts"], ["cur", "Editnow.ts5s"]]);

  await row.render({ ...stored, state: "done" });
  assert.deepEqual(steps(), [["", "st st-done", "Stored"]]);
  assert.deepEqual(tools(), [["", "Readold.ts ×24s"]]);

  await row.render({ steps: [{ title: "Next", status: "pending" }] });
  assert.equal(find(".task-cols").getAttribute("class"), "task-cols single");
  assert.deepEqual(steps(), [["", "st st-wait", "Next"]]);
  await row.render({ tools: [tool("a")] });
  assert.equal(find(".task-cols").getAttribute("class"), "task-cols single");
  assert.equal(find(".task-steps"), null);
  await row.render({ state: "running" }, { member: { ...member, activity: { started_at: 40, steps: [], recent: [], current: null } } });
  assert.equal(find(".task-cols"), null);
  await row.render({ state: "running" }, { member: { ...member, activity: { ...member.activity, steps: [], recent: [] } } });
  assert.deepEqual(tools(), [["cur", "Editnow.ts5s"]], "a running tool alone is enough for the list");
});

test("the details show the note, a tool count or that it was cancelled", async (t) => {
  const row = await mount(t, { state: "done", tool_count: 1 });
  await toggle(true);
  const detail = () => find(".task-detail").textContent.replace(/<!-- -->/g, "");
  const note = () => all(".task-detail > .small").map((el) => [el.className, el.textContent]);
  assert.deepEqual(note(), [["small muted num", "1 tool call"]]);
  await row.render({ state: "done", tool_count: 4 });
  assert.equal(detail(), "4 tool calls");
  await row.render({ state: "done" });
  assert.equal(detail(), "0 tool calls");
  // A note replaces the count of zero, but a real count stays beside it.
  await row.render({ state: "done", note: "Fine" });
  assert.deepEqual(note(), [["small muted", "Fine"]]);
  await row.render({ state: "done", note: "Fine", tool_count: 2 });
  assert.deepEqual(note(), [["small muted", "Fine"], ["small muted num", "2 tool calls"]]);
  await row.render({ state: "done", steps: [{ title: "s", status: "done" }] });
  assert.doesNotMatch(detail(), /tool call/);
  await row.render({ state: "done" }, { messages: { chat: [chat], attachments: [] } });
  assert.doesNotMatch(detail(), /tool call/);
  assert.match(detail(), /Working on it/);

  await row.render({ state: "cancelled" }, { messages: undefined });
  assert.equal(detail(), "Cancelled.");
  await row.render({ state: "cancelled", note: "Dropped" });
  assert.equal(detail(), "Dropped");
  await row.render({ state: "cancelled" }, { messages: { chat: [chat], attachments: [] } });
  assert.doesNotMatch(detail(), /Cancelled\./);

  await row.render({ state: "blocked", note: "Broke" });
  assert.equal(find(".task-detail > .small").className, "small err");
  const question = { kind: "user", question: "Which?", ask: null };
  await row.render({ state: "needs_user", note: "Which?", wait: question });
  assert.equal(detail().split("Which?").length, 2);
  await row.render({ state: "waiting_provider", note: "Asked", wait: { kind: "provider", question: "API?", retry_at: null } });
  assert.doesNotMatch(detail(), /Asked/);
  await row.render({ state: "waiting_provider", note: "Asked", wait: { kind: "provider", question: null, retry_at: null } });
  assert.match(detail(), /Asked/);
});

test("the blocker names the assignee by label, else by provider", async (t) => {
  const row = await mount(t, { wait: { kind: "quota", retry_at: null } });
  await toggle(true);
  assert.match(find(".task-detail").textContent, /^Claude reached its usage limit/);
  await row.render({ wait: { kind: "quota", retry_at: null } }, { member: { id: 1, label: "Builder", app: "claude_code" } });
  assert.match(find(".task-detail").textContent, /^Builder reached its usage limit/);
});

test("the actions follow the state, wait for the request and report its failure", async (t) => {
  let pending = Promise.withResolvers();
  const actions = [];
  const row = await mount(t, {}, { onAction: (...args) => { actions.push(args); return pending.promise; } });
  await toggle(true);
  const button = (name) => all(".task-acts button").find((b) => b.textContent === name);
  assert.deepEqual(buttons(), ["Mark done", "Cancel"]);
  for (const [state, extra, expected] of [
    ["failed", {}, ["Retry", "Mark done", "Cancel"]],
    ["blocked", { can_request_review: true }, ["Retry", "Request review", "Mark done", "Cancel"]],
    ["needs_user", { can_request_review: true }, ["Request review", "Mark done", "Cancel"]],
  ]) {
    await row.render({ state, ...extra });
    assert.deepEqual(buttons(), expected, state);
  }
  for (const state of ["done", "cancelled"]) {
    await row.render({ state, can_request_review: true });
    assert.equal(find(".task-acts"), null, state);
  }

  await row.render({ state: "failed", can_request_review: true });
  for (const [name, action] of [["Retry", "retry"], ["Request review", "review"], ["Mark done", "done"], ["Cancel", "cancel"]]) {
    await act(async () => button(name).click());
    assert.deepEqual(actions.at(-1), [7, action]);
    assert.ok(all(".task-acts button").every((b) => b.disabled), name);
    assert.equal(find(".task-retry").disabled, true);
    await act(async () => pending.reject(`${name} failed`));
    pending = Promise.withResolvers();
    assert.ok(all(".task-acts button").every((b) => !b.disabled), name);
    assert.equal(find('[role="alert"]').textContent, `${name} failed`);
  }

  // The failure stays while the task is closed, and the next request clears it.
  await toggle(false);
  assert.equal(find(".task-detail"), null);
  await toggle(true);
  assert.equal(find('[role="alert"]').textContent, "Cancel failed");
  await act(async () => button("Retry").click());
  assert.equal(find('[role="alert"]'), null);
  await act(async () => pending.resolve());
  assert.equal(find('[role="alert"]'), null);
});
