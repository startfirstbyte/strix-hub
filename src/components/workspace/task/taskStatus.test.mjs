// Locks the icon, classes and wording a task row shows for each state. Run: npm test.
import assert from "node:assert/strict";
import { after, before, test } from "node:test";
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { createServer } from "vite";

let server, taskStatus, Icon, retryTime;

before(async () => {
  server = await createServer({
    configFile: false,
    optimizeDeps: { noDiscovery: true },
    server: { middlewareMode: true, watch: null, ws: false },
  });
  ({ taskStatus } = await server.ssrLoadModule("/src/components/workspace/task/taskStatus.tsx"));
  ({ Icon } = await server.ssrLoadModule("/src/lib/icons.tsx"));
  ({ retryTime } = await server.ssrLoadModule("/src/lib/api/format.ts"));
});
after(() => server?.close());

const links = { onOpenTask() {}, onOpenApproval() {}, onShowQuestion() {} };
const html = (node) => renderToStaticMarkup(createElement("div", null, node)).slice("<div>".length, -"</div>".length);
const text = (node) => html(node).replace(/<!-- -->/g, "").replace(/<[^>]*>/g, "");
const status = (fields, member) => taskStatus({
  state: "queued", wait: null, waiting_for: null, run_seconds: 0, ...fields,
}, member, links);
const RETRY = 1_800_000_000;

test("each state has its icon and classes", () => {
  const cases = [
    ["done", "okCircle", "st-done", "task-status num", "Done"],
    ["running", "spinner", "st-run", "task-status live", "Running"],
    ["queued", "dashCircle", "st-wait", "task-status", "Queued"],
    ["todo", "dashCircle", "st-wait", "task-status", "Queued"],
    ["waiting_dep", "dashCircle", "st-wait", "task-status", "Waiting"],
    ["needs_user", "hand", "st-ask", "task-status ask", "Waiting for your OK"],
    ["waiting_provider", "dashCircle", "st-wait", "task-status", "Waiting for provider"],
    ["blocked", "hand", "st-err", "task-status err", "Blocked"],
    ["failed", "xCircle", "st-err", "task-status err", "Failed"],
    ["cancelled", "minus", "st-wait", "task-status", "Cancelled"],
    ["something-new", "minus", "st-wait", "task-status", "Cancelled"],
  ];
  for (const [state, icon, iconClass, className, content] of cases) {
    const shown = status({ state });
    assert.equal(html(shown.statusIcon), html(Icon[icon](16)), state);
    assert.equal(shown.statusIconClass, iconClass, state);
    assert.equal(shown.statusClass, className, state);
    assert.equal(text(shown.statusContent), content, state);
  }
});

test("a finished or held task says how long it ran and when Strix retries", () => {
  assert.equal(status({ state: "done", run_seconds: 65 }).statusContent, "Done · 1m 05s");
  assert.equal(status({ wait: { kind: "quota", retry_at: null } }).statusContent, "Waiting for quota");
  assert.equal(status({ wait: { kind: "quota", retry_at: RETRY } }).statusContent,
    `Waiting for quota · retries ${retryTime(RETRY)}`);
  assert.equal(status({ wait: { kind: "retry", retry_at: RETRY } }).statusContent, `Retries ${retryTime(RETRY)}`);
  assert.equal(status({ state: "failed", wait: { kind: "retry", retry_at: RETRY } }).statusContent,
    `Failed · retries ${retryTime(RETRY)}`);
  const provider = { state: "waiting_provider", waiting_for: "Codex" };
  assert.equal(status({ ...provider, wait: { kind: "provider", retry_at: null } }).statusContent, "Waiting for Codex");
  assert.equal(status({ ...provider, wait: { kind: "provider", retry_at: RETRY } }).statusContent,
    `Waiting for Codex · retries ${retryTime(RETRY)}`);
});

test("waits on the user or on other tasks link to where the reader can act", () => {
  assert.equal(status({ state: "needs_user", wait: { kind: "user" } }).statusContent, "Waiting for you");
  const approval = status({ state: "needs_user", wait: { kind: "approval", request_id: 4 } });
  assert.match(html(approval.statusContent), /^<button type="button" class="task-link">Waiting for your OK<\/button>$/);
  const waiting = status({
    state: "waiting_dep",
    wait: { kind: "dependencies", tasks: [{ id: 1, label: "Design" }, { id: 2, label: "Code Review" }] },
  });
  assert.equal(text(waiting.statusContent), "Waiting for design, code review");
  assert.match(html(waiting.statusContent), /^<span>Waiting for /);
});

test("a running task shows the tool it runs, thinking, or just running", (t) => {
  t.mock.method(Date, "now", () => 100_000);
  const member = (activity) => ({ id: 1, label: "Code", activity });
  const running = (activity) => html(status({ state: "running" }, member(activity)).statusContent);
  const tool = { tool: "Read", detail: "a.ts", title: null };

  assert.equal(running(null), "Running");
  assert.equal(text(status({ state: "running" }, member({ started_at: 40, current: null })).statusContent), "Thinking…1m 00s");
  assert.equal(text(status({ state: "running" }, member({ started_at: 40, current: { ...tool, started_at: 95 } })).statusContent),
    "Running Reada.ts5s");
  // A tool without a start time uses the turn's, and one without detail or title has no text.
  assert.equal(text(status({ state: "running" }, member({ started_at: 40, current: { tool: "Wait", detail: "" } })).statusContent),
    "Running Wait1m 00s");
  assert.doesNotMatch(running({ started_at: 40, current: { tool: "Wait", detail: "" } }), /mono/);
  assert.match(running({ started_at: 40, current: { tool: "Wait", detail: "", title: "Wait for CI" } }), /tool-title/);
});
