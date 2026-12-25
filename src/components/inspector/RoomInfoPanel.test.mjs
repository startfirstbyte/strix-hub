import assert from "node:assert/strict";
import { test } from "node:test";
import { parseHTML } from "linkedom";
import { act, createElement } from "react";
import { createServer } from "vite";

function pr(number, state, extra = {}) {
  return {
    repo: "acme/api", number, linked_by: "agent", title: `Change ${number}`, url: "", state,
    checks: "", failing: "", review: "", conflict: false, additions: 1, deletions: 2, comments: 0, checked_at: null,
    ...extra,
  };
}

function envWith(prs) {
  return { project: "api", folder: null, git: null, agents_connected: 2, prs };
}

const RULE = { id: 5, project_id: 3, provider: "claude", rule: "Bash(npm test)", scope: "always" };

async function mountPanel(t, initialProps, respond = () => []) {
  const { window, document } = parseHTML("<html><body><div id='root'></div></body></html>");
  document.oninput = null;
  const restores = Object.entries({ window, document, IS_REACT_ACT_ENVIRONMENT: true }).map(([name, value]) => {
    const descriptor = Object.getOwnPropertyDescriptor(globalThis, name);
    Object.defineProperty(globalThis, name, { configurable: true, writable: true, value });
    return () => {
      if (descriptor) Object.defineProperty(globalThis, name, descriptor);
      else delete globalThis[name];
    };
  });
  const requests = [];
  window.__TAURI_INTERNALS__ = {
    async invoke(command, { method, path }) {
      assert.equal(command, "api");
      requests.push(`${method} ${path}`);
      return respond(method, path);
    },
  };

  const server = await createServer({
    configFile: false,
    optimizeDeps: { noDiscovery: true },
    server: { middlewareMode: true, watch: null, ws: false },
  });
  const { default: RoomInfoPanel } = await server.ssrLoadModule("/src/components/inspector/RoomInfoPanel.tsx");
  const { createRoot } = await import("react-dom/client");
  const root = createRoot(document.getElementById("root"));
  // One hook, because React needs the DOM globals until it has unmounted.
  t.after(async () => {
    await act(async () => root.unmount());
    await server.close();
    restores.forEach((restore) => restore());
  });

  let props = {
    code: "demo", env: envWith([]), error: null, projectId: 3,
    onReload: async () => {}, onClose: () => {}, onMembers: () => {},
    ...initialProps,
  };
  const render = (changes = {}) => act(async () => {
    props = { ...props, ...changes };
    root.render(createElement(RoomInfoPanel, props));
  });
  await render();

  const buttons = () => Array.from(document.querySelectorAll("button"));
  return {
    window,
    document,
    requests,
    render,
    text: () => document.body.textContent,
    button: (name) => buttons().find((b) => (b.getAttribute("aria-label") ?? b.textContent) === name),
    click: (element) => act(async () => element.dispatchEvent(new window.Event("click", { bubbles: true }))),
    titles: () => Array.from(document.querySelectorAll(".pr-title"), (title) => title.textContent),
    async type(input, value) {
      await act(async () => {
        // The prototype setter bypasses React's value tracker, so React sees a change.
        Object.getOwnPropertyDescriptor(window.HTMLInputElement.prototype, "value").set.call(input, value);
        input.dispatchEvent(new window.Event("input", { bubbles: true }));
      });
    },
    submit: (form) => act(async () => {
      form.dispatchEvent(new window.Event("submit", { bubbles: true, cancelable: true }));
    }),
  };
}

test("lists open pull requests first and keeps finished ones collapsed", async (t) => {
  const h = await mountPanel(t, {
    env: envWith([
      pr(1, "merged"),
      pr(2, "open", { checks: "fail", failing: "1 check", conflict: true }),
      pr(3, "draft", { checks: "pending", review: "approved" }),
      pr(4, "merged"),
    ]),
  });

  assert.deepEqual(h.titles(), ["Change 2", "Change 3"]);
  for (const status of ["Checks failing: 1 check", "Merge conflict", "Draft", "Checks running", "Approved"]) {
    assert.ok(h.text().includes(status), status);
  }
  const more = h.button("Show 2 merged");
  assert.equal(more.getAttribute("aria-expanded"), "false");

  await h.click(more);
  assert.deepEqual(h.titles(), ["Change 2", "Change 3", "Change 1", "Change 4"]);
  assert.equal(h.button("Hide merged").getAttribute("aria-expanded"), "true");

  await h.render({ env: envWith([pr(5, "closed", { linked_by: "branch" })]) });
  assert.ok(h.button("Hide merged or closed"));
  await h.click(h.button("By agents"));
  assert.match(h.text(), /No pull requests linked by agents\./);
});

test("tells loading, load failure and refresh failure apart", async (t) => {
  let warning = "rate limited\nsecond line";
  const h = await mountPanel(t, { env: null }, (method) => (method === "POST" ? { warning } : []));
  const panel = () => h.document.querySelector("aside");

  assert.equal(panel().getAttribute("aria-busy"), "true");
  assert.ok(h.document.querySelector(".side-skeleton"));
  assert.equal(h.document.querySelector('[role="alert"]'), null);

  await h.render({ error: "Hub offline" });
  assert.equal(h.document.querySelector('[role="alert"]').textContent, "Could not load room info: Hub offline");
  assert.equal(h.document.querySelector(".side-skeleton"), null);
  assert.equal(panel().getAttribute("aria-busy"), null);

  await h.render({ env: envWith([pr(2, "open")]) });
  assert.equal(h.document.querySelector('[role="alert"]').textContent, "Could not refresh room info: Hub offline");
  assert.deepEqual(h.titles(), ["Change 2"]);

  await h.render({ error: null });
  await h.click(h.button("Refresh changes"));
  assert.match(h.document.querySelector('[role="alert"]').textContent, /^Could not read pull requests: rate limited(?!.*second)/);
  assert.deepEqual(h.titles(), ["Change 2"]);

  warning = null;
  await h.click(h.button("Try again"));
  assert.equal(h.document.querySelector('[role="alert"]'), null);
});

test("keeps the typed text and shows a failed link beside the field", async (t) => {
  const h = await mountPanel(t, {}, (method, path) => {
    if (method === "POST" && path === "/rooms/demo/prs") throw new Error("Pull request not found");
    return [];
  });
  const toggle = h.button("Link a pull request");
  assert.equal(toggle.getAttribute("aria-expanded"), "false");
  assert.equal(h.document.querySelector("input"), null);

  await h.click(toggle);
  assert.equal(toggle.getAttribute("aria-expanded"), "true");
  const input = h.document.querySelector("input");
  assert.equal(h.document.querySelector("label").getAttribute("for"), input.id);

  await h.type(input, "24x");
  await h.submit(h.document.querySelector("form"));
  assert.equal(input.value, "24x");
  assert.equal(input.getAttribute("aria-invalid"), "true");
  const described = h.document.getElementById(input.getAttribute("aria-describedby"));
  assert.match(described.textContent, /Pull request not found/);
  assert.ok(!h.requests.includes("POST /rooms/demo/env/refresh"));

  await h.type(input, "248");
  assert.equal(input.getAttribute("aria-invalid"), null);
  assert.doesNotMatch(h.text(), /Pull request not found/);
});

test("closes the link form after a successful link and ignores a second submit while pending", async (t) => {
  let finishLink;
  const h = await mountPanel(t, {}, (method, path) => {
    if (method === "POST" && path === "/rooms/demo/prs") return new Promise((resolve) => { finishLink = resolve; });
    return method === "POST" ? { warning: null } : [];
  });
  const toggle = h.button("Link a pull request");
  await h.click(toggle);
  await h.type(h.document.querySelector("input"), "248");
  const form = h.document.querySelector("form");
  await h.submit(form);
  await h.submit(form);
  await h.click(toggle);
  assert.ok(h.document.querySelector("form"));

  await act(async () => finishLink(null));
  assert.equal(h.requests.filter((request) => request === "POST /rooms/demo/prs").length, 1);
  assert.ok(h.requests.includes("POST /rooms/demo/env/refresh"));
  assert.equal(h.document.querySelector("form"), null);
  assert.equal(toggle.getAttribute("aria-expanded"), "false");
});

test("does not report a failed rule read as having no saved rules", async (t) => {
  const h = await mountPanel(t, {}, () => { throw new Error("database locked"); });

  assert.match(h.text(), /Could not load saved rules: .*database locked/);
  assert.doesNotMatch(h.text(), /No saved rules/);
});

test("revokes a saved rule and reads the rules again", async (t) => {
  let rules = [RULE];
  const h = await mountPanel(t, {}, (method) => {
    if (method === "DELETE") { rules = []; return null; }
    return rules;
  });

  await h.click(h.button("Revoke Bash(npm test)"));

  assert.deepEqual(h.requests, [
    "GET /projects/3/permission-rules",
    "DELETE /permission-rules/5",
    "GET /projects/3/permission-rules",
  ]);
  assert.match(h.text(), /No saved rules/);
});

test("closes from Escape and the close button and opens members from the Agents count", async (t) => {
  const onClose = t.mock.fn();
  const onMembers = t.mock.fn();
  const h = await mountPanel(t, { onClose, onMembers });
  const escape = () => Object.assign(new h.window.Event("keydown", { bubbles: true, cancelable: true }), { key: "Escape" });
  const panel = h.document.querySelector("aside");

  await act(async () => panel.dispatchEvent(escape()));
  assert.equal(onClose.mock.callCount(), 1);

  const handled = escape();
  handled.preventDefault();
  await act(async () => panel.dispatchEvent(handled));
  assert.equal(onClose.mock.callCount(), 1);

  await h.click(h.button("Close room info"));
  assert.equal(onClose.mock.callCount(), 2);

  await h.click(h.document.querySelector('[title="Open the providers menu"]'));
  assert.equal(onMembers.mock.callCount(), 1);
});
