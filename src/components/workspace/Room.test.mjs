import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { notifyManager, QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { parseHTML } from "linkedom";
import { act, createElement } from "react";
import { createServer } from "vite";

test("permission mode preserves drafts on failure and confirms a successful retry only in the selected room", async (t) => {
  const { window, document } = parseHTML("<html><body><div id='root'></div></body></html>");
  document.oninput = null;
  window.HTMLElement.prototype.scrollIntoView = () => {};
  const storage = new Map([
    ["strix.draft.demo", "Please keep this draft."],
    ["strix.draft.other", "A separate draft."],
  ]);
  const globals = {
    window, document, IS_REACT_ACT_ENVIRONMENT: true,
    ResizeObserver: class { observe() {} disconnect() {} },
    localStorage: {
      getItem: (key) => storage.get(key) ?? null,
      setItem: (key, value) => storage.set(key, value),
      removeItem: (key) => storage.delete(key),
    },
  };
  for (const [name, value] of Object.entries(globals)) {
    const descriptor = Object.getOwnPropertyDescriptor(globalThis, name);
    Object.defineProperty(globalThis, name, { configurable: true, writable: true, value });
    t.after(() => {
      if (descriptor) Object.defineProperty(globalThis, name, descriptor);
      else delete globalThis[name];
    });
  }
  const pendingSave = Promise.withResolvers();
  let demoMode = "manual";
  let attempts = 0;
  window.__TAURI_INTERNALS__ = {
    invoke(command, { method, path, body }) {
      assert.equal(command, "api");
      if (path === "/rooms/demo" || path === "/rooms/other") {
        return Promise.resolve({
          room: { name: "Demo", folder: null, flow: "roles", permission_mode: path === "/rooms/demo" ? demoMode : "manual" },
          members: [], handoffs: [], permission_mode_limits: {},
        });
      }
      if (method === "POST") {
        assert.equal(path, "/rooms/demo/permission-mode", "The pending draft is never sent during the save");
        assert.deepEqual(body, { permission_mode: "auto" });
        if (++attempts === 1) return pendingSave.promise;
        demoMode = body.permission_mode;
        return Promise.resolve({ permission_mode: demoMode });
      }
      if (path.endsWith("/permissions")) {
        return Promise.resolve([{
          id: 12, status: "pending", provider: "codex", from: "Codex", dangerous: true,
          command: "risky command", provider_approval: true, in_turn: true, rule: "", rules: [], created_at: 2,
        }, {
          id: 11, status: "approved_once", delivery: "unconfirmed", from: "Codex",
          command: "npm test", rule: "", rules: [], created_at: 1, decided_at: 2,
        }]);
      }
      if (path.endsWith("/env")) return Promise.resolve(null);
      return Promise.resolve([]);
    },
  };

  const server = await createServer({
    configFile: false,
    optimizeDeps: { noDiscovery: true },
    server: { middlewareMode: true, watch: null, ws: false },
  });
  t.after(() => server.close());
  const { default: Room } = await server.ssrLoadModule("/src/components/workspace/Room.tsx");
  const { createRoot } = await import("react-dom/client");
  const client = new QueryClient();
  const root = createRoot(document.getElementById("root"));
  notifyManager.setScheduler(queueMicrotask);
  t.after(() => notifyManager.setScheduler((callback) => setTimeout(callback, 0)));

  const menu = () => document.querySelector('[aria-haspopup="menu"]');
  const send = () => document.querySelector('[aria-label="Send"]');
  const openRoom = (code) => act(async () => root.render(createElement(QueryClientProvider, { client },
    createElement(Room, { code, key: code, onOpenRoles() {} }),
  )));
  try {
    await openRoom("demo");
    assert.match(document.body.textContent, /Delivery to Codex unconfirmed/);
    const card = document.querySelector('[aria-label="Permission request from Codex"]');
    assert.match(card.textContent, /Strix blocks approval of risky provider actions/);
    assert.deepEqual(Array.from(card.querySelectorAll("button"), (button) => button.textContent), ["Deny"]);
    await act(async () => menu().click());
    const auto = Array.from(document.querySelectorAll('[role="menuitemradio"]'))
      .find((item) => item.textContent.startsWith("Auto"));
    await act(async () => auto.click());
    assert.ok(send().disabled);
    await openRoom("other");
    assert.equal(send().disabled, false);
    await openRoom("demo");
    assert.equal(storage.get("strix.draft.demo"), "Please keep this draft.");
    assert.ok(send().disabled);
    await act(async () => pendingSave.reject(new Error("Permission mode could not be saved")));
    assert.equal(menu().getAttribute("aria-label"), "Permission mode: Manual (legacy)");
    assert.equal(document.querySelector("textarea").value, "Please keep this draft.");
    assert.equal(storage.get("strix.draft.demo"), "Please keep this draft.");
    assert.match(document.querySelector('[role="alert"]').textContent, /Permission mode could not be saved/);
    assert.equal(send().disabled, false);

    await act(async () => menu().click());
    const options = document.querySelectorAll('[role="menuitemradio"]');
    await act(async () => options[0].dispatchEvent(new window.Event("pointerdown", { bubbles: true })));
    await act(async () => options[1].dispatchEvent(new window.Event("focusout", { bubbles: true })));
    await act(async () => options[0].click());
    assert.equal(attempts, 2);
    assert.equal(menu().getAttribute("aria-label"), "Permission mode: Auto");
    assert.equal(document.querySelector('[role="alert"]'), null);
    assert.equal(document.querySelector("#msg").value, "Please keep this draft.");
    await openRoom("other");
    assert.equal(menu().getAttribute("aria-label"), "Permission mode: Manual (legacy)");
    assert.equal(storage.get("strix.draft.other"), "A separate draft.");
    assert.equal(send().disabled, false);
    await openRoom("demo");
    assert.equal(menu().getAttribute("aria-label"), "Permission mode: Auto");
    assert.equal(storage.get("strix.draft.demo"), "Please keep this draft.");
    assert.equal(send().disabled, false);
  } finally {
    await act(async () => root.unmount());
    client.clear();
  }
});

test("Room portals controls into the shared header and resets expanded Canvas on close", async (t) => {
  const { window, document } = parseHTML("<html><body><div id='header'></div><div id='root'></div></body></html>");
  document.oninput = null;
  window.HTMLElement.prototype.scrollIntoView = () => {};
  window.HTMLElement.prototype.getBoundingClientRect = () => ({ left: 420, right: 1440 });
  let reducedMotion = false;
  window.matchMedia = () => ({ matches: reducedMotion });
  const slides = [];
  window.HTMLElement.prototype.animate = function (frames) {
    const slide = { element: this, frames, cancelled: false };
    slides.push(slide);
    slide.cancel = () => { slide.cancelled = true; };
    return slide;
  };
  const storage = new Map();
  const globals = {
    window,
    document,
    IS_REACT_ACT_ENVIRONMENT: true,
    ResizeObserver: class { observe() {} disconnect() {} },
    getComputedStyle: () => ({ minWidth: "320px" }),
    localStorage: {
      getItem: (key) => storage.get(key) ?? null,
      setItem: (key, value) => storage.set(key, value),
      removeItem: (key) => storage.delete(key),
    },
  };
  for (const [name, value] of Object.entries(globals)) {
    const descriptor = Object.getOwnPropertyDescriptor(globalThis, name);
    Object.defineProperty(globalThis, name, { configurable: true, writable: true, value });
    t.after(() => {
      if (descriptor) Object.defineProperty(globalThis, name, descriptor);
      else delete globalThis[name];
    });
  }
  window.__TAURI_INTERNALS__ = {
    convertFileSrc: () => "about:blank",
    invoke(command, { path }) {
      assert.equal(command, "api");
      if (path === "/rooms/demo") {
        return Promise.resolve({
          room: { name: "Demo", folder: "project", flow: "roles", permission_mode: "auto" },
          members: [], handoffs: [], permission_mode_limits: {},
        });
      }
      if (path === "/rooms/demo/canvas") {
        return Promise.resolve({ version: 1, pages: [{ name: "Home", boards: [{ file: "index.html", width: 100, height: 100 }] }] });
      }
      if (path.endsWith("/env")) return Promise.resolve(null);
      return Promise.resolve([]);
    },
  };

  const server = await createServer({
    configFile: false,
    optimizeDeps: { noDiscovery: true },
    server: { middlewareMode: true, watch: null, ws: false },
  });
  t.after(() => server.close());
  const { default: Room } = await server.ssrLoadModule("/src/components/workspace/Room.tsx");
  const { createRoot } = await import("react-dom/client");
  const client = new QueryClient();
  const header = document.getElementById("header");
  const rootEl = document.getElementById("root");
  const root = createRoot(rootEl);
  notifyManager.setScheduler(queueMicrotask);
  t.after(() => notifyManager.setScheduler((callback) => setTimeout(callback, 0)));

  try {
    await act(async () => root.render(createElement(QueryClientProvider, { client },
      createElement(Room, { code: "demo", header, onOpenRoles() {} }),
    )));
    assert.ok(header.querySelector(".room-head"));
    assert.equal(rootEl.querySelector(".room-head"), null);

    await act(async () => header.querySelector('[aria-label="Open canvas"]').click());
    assert.ok(rootEl.querySelector(".canvas"));
    assert.ok(rootEl.querySelector('[aria-label="Resize chat"]'));
    assert.notEqual(rootEl.querySelector(".room").style.display, "none");
    assert.equal(slides.length, 2);
    assert.equal(slides[0].element, rootEl.querySelector(".splitter"));
    assert.equal(slides[1].element, rootEl.querySelector(".canvas"));
    for (const slide of slides) {
      assert.deepEqual(slide.frames, [{ transform: "translateX(1020px)" }, { transform: "translateX(0)" }]);
    }

    await act(async () => rootEl.querySelector('[aria-label="Close canvas"]').click());
    assert.equal(slides.length, 4);
    assert.deepEqual(slides[3].frames, [...slides[1].frames].reverse());
    assert.ok(rootEl.querySelector(".canvas"));
    await act(async () => header.querySelector('[aria-label="Open canvas"]').click());
    assert.equal(slides[2].onfinish, null);
    assert.ok(slides[3].cancelled);

    await act(async () => rootEl.querySelector('[aria-label="Expand canvas"]').click());
    assert.equal(rootEl.querySelector(".room").style.display, "none");
    assert.equal(rootEl.querySelector('[aria-label="Resize chat"]'), null);

    await act(async () => header.querySelector('[aria-label="Close canvas"]').click());
    assert.equal(slides.at(-1).element, rootEl.querySelector(".canvas"));
    await act(async () => slides.at(-1).onfinish());
    assert.equal(rootEl.querySelector(".canvas"), null);
    assert.ok(slides.every(slide => slide.cancelled));
    assert.notEqual(rootEl.querySelector(".room").style.display, "none");

    slides.length = 0;
    reducedMotion = true;
    await act(async () => header.querySelector('[aria-label="Open canvas"]').click());
    assert.equal(slides.length, 0);
    assert.ok(rootEl.querySelector(".canvas"));
    assert.ok(rootEl.querySelector('[aria-label="Resize chat"]'));
    assert.notEqual(rootEl.querySelector(".room").style.display, "none");
  } finally {
    await act(async () => root.unmount());
    client.clear();
  }
});

test("Labels room renders compact breadcrumb header, ProvidersMenuPopover, and AddProviderPopover", async (t) => {
  const { window, document } = parseHTML("<html><body><div id='header'></div><div id='root'></div></body></html>");
  document.oninput = null;
  window.HTMLElement.prototype.scrollIntoView = () => {};
  window.HTMLElement.prototype.getBoundingClientRect = () => ({ left: 0, top: 0, right: 800, bottom: 600 });
  const storage = new Map();
  const globals = {
    window,
    document,
    IS_REACT_ACT_ENVIRONMENT: true,
    ResizeObserver: class { observe() {} disconnect() {} },
    getComputedStyle: () => ({ minWidth: "320px" }),
    localStorage: {
      getItem: (key) => storage.get(key) ?? null,
      setItem: (key, value) => storage.set(key, value),
      removeItem: (key) => storage.delete(key),
    },
  };
  for (const [name, value] of Object.entries(globals)) {
    const descriptor = Object.getOwnPropertyDescriptor(globalThis, name);
    Object.defineProperty(globalThis, name, { configurable: true, writable: true, value });
    t.after(() => {
      if (descriptor) Object.defineProperty(globalThis, name, descriptor);
      else delete globalThis[name];
    });
  }

  let labels = [
    { id: 1, name: "Planning", builtin: true, writes_code: false, instructions: "" },
    { id: 2, name: "Code", builtin: true, writes_code: true, instructions: "" },
    { id: 3, name: "Design", builtin: true, writes_code: false, instructions: "" },
    { id: 4, name: "Testing", builtin: true, writes_code: false, instructions: "" },
  ];
  let members = [
    {
      id: 10, label: "Codex", app: "codex", role: null, status: "waiting", observer: false,
      launched: true, model: "gpt-5.4", effort: "high", wake_error: null, writer: true,
      asleep: false, master: true, labels: [labels[0], labels[1]],
    },
    {
      id: 11, label: "Antigravity", app: "antigravity", role: null, status: "offline", observer: false,
      launched: true, model: "gemini-4-neon-high", effort: null, wake_error: null, writer: false,
      asleep: false, master: false, labels: [labels[2]],
    },
  ];
  const calls = [];
  window.__TAURI_INTERNALS__ = {
    convertFileSrc: () => "about:blank",
    invoke(command, { method, path, body }) {
      assert.equal(command, "api");
      calls.push({ method, path, body });
      if (path === "/rooms/lab") {
        return Promise.resolve({
          room: {
            id: 1, code: "lab", name: "Compact room header", goal: "", mode: "review",
            permission_mode: "manual", flow: "labels", project: "strix", folder: "/repo/strix",
            pending_permissions: 0, project_id: 1, pinned: false,
          },
          members,
          handoffs: [],
          permission_mode_limits: {},
        });
      }
      if (path === "/labels" && method === "GET") return Promise.resolve(labels);
      if (path === "/labels" && method === "POST") {
        const created = { id: 99, name: body.name, builtin: false, writes_code: false, instructions: "" };
        labels = [...labels, created];
        return Promise.resolve(created);
      }
      if (path === "/providers") {
        return Promise.resolve([
          { provider: "claude", path: "/usr/bin/claude", version: "2.0", models: ["sonnet", "opus"], logged_in: true, login_expires_at: null },
          { provider: "antigravity", path: "/usr/bin/agy", version: "1.0", models: ["gemini-4-neon-high", "gemini-4-neon-low"], logged_in: true, login_expires_at: null },
          { provider: "codex", path: "/usr/bin/codex", version: "1.0", models: ["gpt-5.4"], logged_in: true, login_expires_at: null },
        ]);
      }
      if (path === "/members/11/labels" && method === "POST") {
        members = members.map((m) => (m.id === 11
          ? {
            ...m,
            labels: labels.filter((l) => body.label_ids.includes(l.id)),
            ...(body.model !== undefined ? { model: body.model } : {}),
            ...(body.effort !== undefined ? { effort: body.effort } : {}),
          }
          : m));
        return Promise.resolve({ ok: true });
      }
      if (path === "/rooms/lab/master" && method === "POST") {
        members = members.map((m) => ({ ...m, master: m.id === body.member_id }));
        return Promise.resolve({ ok: true });
      }
      if (path === "/members/11/resume" && method === "POST") {
        members = members.map((m) => (m.id === 11 ? { ...m, status: "waiting" } : m));
        return Promise.resolve({ ok: true });
      }
      if (path === "/members/11/restart" && method === "POST") return Promise.resolve({ ok: true });
      if (path === "/members/11/remove" && method === "POST") {
        members = members.filter((m) => m.id !== 11);
        return Promise.resolve({ ok: true });
      }
      if (path === "/rooms/lab/agents" && method === "POST") {
        const added = {
          id: 12,
          label: body.provider === "claude" ? "Claude" : "Antigravity",
          app: body.provider === "claude" ? "claude_code" : "antigravity",
          role: null, status: "waiting", observer: false, launched: true,
          model: body.model, effort: body.effort, wake_error: null, writer: false,
          asleep: false, master: false,
          labels: labels.filter((l) => body.label_ids.includes(l.id)),
        };
        members = [...members, added];
        return Promise.resolve({ id: added.id });
      }
      if (path.endsWith("/env")) {
        return Promise.resolve({
          room: "lab", project: "strix", folder: "/repo/strix", project_id: 1,
          pending_permissions: 0, git: { branch: "main", upstream: null, ahead: 0, behind: 0, dirty: 0, repo: null, checked_at: 1 },
          members: [], agents: members.length, agents_connected: members.length, context: { used: 1000, budget: 32000 },
          prs: [], canvas_version: 0,
        });
      }
      if (path === "/projects/1/permission-rules") return Promise.resolve([]);
      return Promise.resolve([]);
    },
  };

  const server = await createServer({
    configFile: false,
    optimizeDeps: { noDiscovery: true },
    server: { middlewareMode: true, watch: null, ws: false },
  });
  t.after(() => server.close());
  const { default: Room } = await server.ssrLoadModule("/src/components/workspace/Room.tsx");
  const { createRoot } = await import("react-dom/client");
  const client = new QueryClient();
  const header = document.getElementById("header");
  const rootEl = document.getElementById("root");
  const root = createRoot(rootEl);
  notifyManager.setScheduler(queueMicrotask);
  t.after(() => notifyManager.setScheduler((callback) => setTimeout(callback, 0)));

  try {
    await act(async () => root.render(createElement(QueryClientProvider, { client },
      createElement(Room, { code: "lab", header, onOpenRoles() {} }),
    )));

    // Compact breadcrumb header & no separate provider strip/grid.
    assert.equal(header.querySelector(".crumb-folder").textContent, "strix");
    assert.equal(header.querySelector(".crumb-title").textContent, "Compact room header");
    assert.equal(rootEl.querySelector(".members-strip"), null);
    assert.equal(rootEl.querySelector(".members-grid"), null);
    assert.ok(header.querySelector('[aria-label^="Environment and changes"]').classList.contains("icon-btn-sm"));
    assert.ok(header.querySelector('[aria-label="Open canvas"]').classList.contains("icon-btn-sm"));
    assert.equal(header.querySelector(".header-add button").textContent, "+ Claude");
    assert.match(header.querySelector(".header-providers button").textContent, /^Providers 2/);

    // Open Providers menu, switch to Antigravity, toggle label, create custom label, make Master, expand model/effort, resume, and close with Escape.
    await act(async () => header.querySelector(".header-providers button").click());
    const menu = header.querySelector("#providers-menu");
    assert.ok(menu);
    const agyTab = Array.from(menu.querySelectorAll(".provider-switch button")).find((b) => b.textContent.includes("Antigravity"));
    await act(async () => agyTab.click());
    assert.equal(menu.querySelector(".prov-pop-title").textContent, "Antigravity");

    // Toggle Testing label on Antigravity.
    const testingChip = Array.from(menu.querySelectorAll(".prov-pop-labs button")).find((b) => b.textContent === "Testing");
    await act(async () => testingChip.click());
    assert.ok(calls.some((c) => c.path === "/members/11/labels" && c.body.label_ids.includes(4)));

    // Open inline custom label picker, press Escape to close only the inner picker, then reopen and create a label.
    await act(async () => menu.querySelector(".lab-sm.is-add").click());
    const inlinePicker = menu.querySelector(".label-inline");
    assert.ok(inlinePicker);
    await act(async () => {
      inlinePicker.dispatchEvent(Object.assign(new window.Event("keydown", { bubbles: true, cancelable: true }), { key: "Escape" }));
    });
    assert.equal(header.querySelector(".label-inline"), null);
    assert.ok(header.querySelector("#providers-menu"));

    // Make Antigravity Master and resume offline session.
    await act(async () => menu.querySelector(".master-pill-sm").click());
    assert.ok(calls.some((c) => c.path === "/rooms/lab/master" && c.body.member_id === 11));
    const resumeBtn = Array.from(menu.querySelectorAll(".prov-pop-foot button")).find((b) => b.textContent.includes("Resume"));
    await act(async () => resumeBtn.click());
    assert.ok(calls.some((c) => c.path === "/members/11/resume"));

    // Expand Model & effort and change effort.
    await act(async () => menu.querySelector(".prov-pop-toggle").click());
    assert.ok(menu.querySelector(".prov-pop-grid"));
    const lowBtn = Array.from(menu.querySelectorAll(".prov-pop-grid .seg-sm button")).find((b) => b.textContent === "Low");
    await act(async () => lowBtn.click());
    assert.ok(calls.some((c) => c.path === "/members/11/labels" && c.body.model === "gemini-4-neon-low"));

    // Remove Antigravity -> 2 missing -> centered button becomes "+ Provider".
    const removeBtn = Array.from(menu.querySelectorAll(".prov-pop-foot button")).find((b) => b.textContent.includes("Remove"));
    await act(async () => removeBtn.click());
    assert.ok(calls.some((c) => c.path === "/members/11/remove"));
    await act(async () => {
      header.querySelector("#providers-menu").dispatchEvent(
        Object.assign(new window.Event("keydown", { bubbles: true, cancelable: true }), { key: "Escape" }),
      );
    });
    assert.equal(header.querySelector("#providers-menu"), null);
    assert.equal(header.querySelector(".header-add button").textContent, "+ Provider");

    // Open AddProviderPopover, switch between Claude & Antigravity, and add Claude.
    await act(async () => header.querySelector(".header-add button").click());
    const addPop = header.querySelector('[aria-label="Add provider"]');
    assert.ok(addPop);
    assert.equal(addPop.querySelectorAll('[aria-label="Provider"] button').length, 2);
    await act(async () => Array.from(addPop.querySelectorAll(".prov-pop-foot button")).find((b) => b.textContent.startsWith("Add ")).click());
    assert.ok(calls.some((c) => c.path === "/rooms/lab/agents" && c.body.provider === "claude"));
    assert.equal(header.querySelector(".header-add button").textContent, "+ Antigravity");

    // EnvPopover "Agents" button opens ProvidersMenuPopover.
    await act(async () => header.querySelector('[aria-label^="Environment and changes"]').click());
    const agentsBtn = Array.from(header.querySelectorAll(".popover button")).find((b) => b.textContent.includes("Agents"));
    await act(async () => agentsBtn.click());
    assert.ok(header.querySelector("#providers-menu"));
  } finally {
    await act(async () => root.unmount());
    client.clear();
  }
});

function readStylesCss() {
  const entry = new URL("../../styles.css", import.meta.url);
  const root = readFileSync(entry, "utf8");
  // Expand each import in place so rules written in the entry file are still checked.
  return root.replace(/@import\s+["']([^"']+)["'];/g, (_, rel) => readFileSync(new URL(rel, entry), "utf8"));
}

function ruleBody(selector) {
  const css = readStylesCss();
  const escaped = selector.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
  const match = css.match(new RegExp(`(?:^|\\n)${escaped}\\s*\\{([^}]*)\\}`));
  assert.ok(match, `Missing CSS rule for ${selector}`);
  return match[1];
}

test("Chat stays centered and matches the composer content cap with Canvas open or closed", () => {
  const form = ruleBody(".composer form");
  assert.match(form, /max-width:\s*980px;/);
  assert.match(form, /margin-inline:\s*auto;/);
  assert.match(ruleBody(".scroll"), /scrollbar-gutter:\s*stable both-edges;/);
  assert.match(ruleBody(".timeline"), /margin-inline:\s*auto;/);
  for (const selector of [".timeline", ".room.split .timeline"]) {
    const rule = ruleBody(selector);
    const padding = rule.match(/padding:\s*\d+px\s+(\d+)px;/);
    const cap = rule.match(/max-width:\s*calc\((\d+)px\s*\+\s*(\d+)px\);/);
    assert.ok(padding && cap, selector);
    assert.equal(Number(cap[1]) + Number(cap[2]) - 2 * Number(padding[1]), 980, selector);
  }
});

test("Header popovers avoid fixed-backdrop traps, stay below modal scrim, and manage AddProviderPopover focus/Escape", async (t) => {
  assert.doesNotMatch(ruleBody(".header-add"), /\btransform\s*:/, ".header-add must not trap fixed .backdrop");
  assert.doesNotMatch(ruleBody(".header-providers"), /\btransform\s*:/, ".header-providers must not trap fixed .backdrop");
  assert.doesNotMatch(ruleBody(".header-add:empty + .header-providers"), /\btransform\s*:/);
  assert.doesNotMatch(ruleBody(".app-header"), /\bz-index\s*:/, ".app-header must stay below .scrim");
  const zIndexOf = (selector) => {
    const m = ruleBody(selector).match(/\bz-index\s*:\s*(\d+)/);
    return m ? Number(m[1]) : null;
  };
  const scrimZ = zIndexOf(".scrim");
  assert.ok(scrimZ !== null);
  for (const layer of [".backdrop", ".compact-pill", ".compact-add-pill", ".popover", ".prov-pop"]) {
    const z = zIndexOf(layer);
    assert.ok(z !== null && z < scrimZ, `${layer} z-index (${z}) must be below .scrim (${scrimZ})`);
  }

  const { window, document } = parseHTML("<html><body><div id='header'></div><div id='root'></div></body></html>");
  document.oninput = null;
  window.HTMLElement.prototype.scrollIntoView = () => {};
  window.HTMLElement.prototype.getBoundingClientRect = () => ({ left: 0, top: 0, right: 800, bottom: 600 });
  let focusedEl = null;
  const origFocus = window.HTMLElement.prototype.focus;
  window.HTMLElement.prototype.focus = function focus() {
    // eslint-disable-next-line @typescript-eslint/no-this-alias -- the focus stub records the element it was called on.
    focusedEl = this;
    return origFocus?.apply(this, arguments);
  };
  const storage = new Map();
  const globals = {
    window,
    document,
    IS_REACT_ACT_ENVIRONMENT: true,
    ResizeObserver: class { observe() {} disconnect() {} },
    getComputedStyle: () => ({ minWidth: "320px" }),
    localStorage: {
      getItem: (key) => storage.get(key) ?? null,
      setItem: (key, value) => storage.set(key, value),
      removeItem: (key) => storage.delete(key),
    },
  };
  for (const [name, value] of Object.entries(globals)) {
    const descriptor = Object.getOwnPropertyDescriptor(globalThis, name);
    Object.defineProperty(globalThis, name, { configurable: true, writable: true, value });
    t.after(() => {
      if (descriptor) Object.defineProperty(globalThis, name, descriptor);
      else delete globalThis[name];
    });
  }

  const labels = [
    { id: 1, name: "Planning", builtin: true, writes_code: false, instructions: "" },
    { id: 2, name: "Code", builtin: true, writes_code: true, instructions: "" },
  ];
  let members = [
    {
      id: 10, label: "Codex", app: "codex", role: null, status: "waiting", observer: false,
      launched: true, model: "gpt-5.4", effort: "high", wake_error: null, writer: true,
      asleep: false, master: true, labels: [labels[0], labels[1]],
    },
  ];
  let nextId = 20;
  window.__TAURI_INTERNALS__ = {
    convertFileSrc: () => "about:blank",
    invoke(command, { method, path, body }) {
      assert.equal(command, "api");
      if (path === "/rooms/lab") {
        return Promise.resolve({
          room: {
            id: 1, code: "lab", name: "Regression room", goal: "", mode: "review",
            permission_mode: "manual", flow: "labels", project: "strix", folder: "/repo/strix",
            pending_permissions: 0, project_id: 1, pinned: false,
          },
          members,
          handoffs: [],
          permission_mode_limits: {},
        });
      }
      if (path === "/labels" && method === "GET") return Promise.resolve(labels);
      if (path === "/providers") {
        return Promise.resolve([
          { provider: "claude", path: "/usr/bin/claude", version: "2.0", models: ["sonnet"], logged_in: true, login_expires_at: null },
          { provider: "antigravity", path: "/usr/bin/agy", version: "1.0", models: ["gemini-4-neon-high"], logged_in: true, login_expires_at: null },
          { provider: "codex", path: "/usr/bin/codex", version: "1.0", models: ["gpt-5.4"], logged_in: true, login_expires_at: null },
        ]);
      }
      if (path === "/rooms/lab/agents" && method === "POST") {
        const added = {
          id: ++nextId,
          label: body.provider === "claude" ? "Claude" : "Antigravity",
          app: body.provider === "claude" ? "claude_code" : "antigravity",
          role: null, status: "waiting", observer: false, launched: true,
          model: body.model, effort: body.effort, wake_error: null, writer: false,
          asleep: false, master: false, labels: [],
        };
        members = [...members, added];
        return Promise.resolve({ id: added.id });
      }
      if (path.endsWith("/remove") && method === "POST") {
        const id = Number(path.split("/")[2]);
        members = members.filter((m) => m.id !== id);
        return Promise.resolve({ ok: true });
      }
      if (path.endsWith("/env")) return Promise.resolve(null);
      return Promise.resolve([]);
    },
  };

  const server = await createServer({
    configFile: false,
    optimizeDeps: { noDiscovery: true },
    server: { middlewareMode: true, watch: null, ws: false },
  });
  t.after(() => server.close());
  const { default: Room } = await server.ssrLoadModule("/src/components/workspace/Room.tsx");
  const { createRoot } = await import("react-dom/client");
  const client = new QueryClient();
  const header = document.getElementById("header");
  const rootEl = document.getElementById("root");
  const root = createRoot(rootEl);
  notifyManager.setScheduler(queueMicrotask);
  t.after(() => notifyManager.setScheduler((callback) => setTimeout(callback, 0)));

  const sendEsc = (target) => act(async () => {
    target.dispatchEvent(Object.assign(new window.Event("keydown", { bubbles: true, cancelable: true }), { key: "Escape" }));
  });

  try {
    await act(async () => root.render(createElement(QueryClientProvider, { client },
      createElement(Room, { code: "lab", header, onOpenRoles() {} }),
    )));

    // 1. Backdrop click & trigger toggle close ProvidersMenuPopover.
    await act(async () => header.querySelector(".header-providers button").click());
    assert.ok(header.querySelector("#providers-menu"));
    await act(async () => header.querySelector(".header-providers .backdrop").click());
    assert.equal(header.querySelector("#providers-menu"), null);

    await act(async () => header.querySelector(".header-providers button").click());
    assert.ok(header.querySelector("#providers-menu"));
    await act(async () => header.querySelector(".header-providers button").click());
    assert.equal(header.querySelector("#providers-menu"), null);

    // 2. AddProviderPopover (2 missing) moves focus inside immediately so Escape closes & returns focus.
    const addTrigger = () => header.querySelector(".header-add button");
    await act(async () => addTrigger().click());
    const addPop = header.querySelector('[aria-label="Add provider"]');
    assert.ok(addPop);
    assert.ok(addPop.contains(focusedEl), "AddProviderPopover should focus inside on open");
    await sendEsc(focusedEl);
    assert.equal(header.querySelector('[aria-label="Add provider"]'), null);
    assert.equal(focusedEl, addTrigger());

    // Backdrop closes AddProviderPopover too.
    await act(async () => addTrigger().click());
    assert.ok(header.querySelector('[aria-label="Add provider"]'));
    await act(async () => header.querySelector(".header-add .backdrop").click());
    assert.equal(header.querySelector('[aria-label="Add provider"]'), null);

    // Add Claude so only 1 provider (Antigravity) remains missing.
    await act(async () => addTrigger().click());
    await act(async () => header.querySelector('[aria-label="Add provider"] .pri-sm').click());
    assert.equal(addTrigger().textContent, "+ Antigravity");

    // 3. AddProviderPopover (1 missing) focuses dialog container; Escape closes nested LabelPicker first, then dialog.
    await act(async () => addTrigger().click());
    const singleAddPop = header.querySelector('[aria-label="Add provider"]');
    assert.equal(focusedEl, singleAddPop);
    await act(async () => singleAddPop.querySelector(".lab-sm.is-add").click());
    assert.ok(singleAddPop.querySelector(".label-inline"));
    await sendEsc(focusedEl);
    assert.equal(singleAddPop.querySelector(".label-inline"), null);
    assert.ok(header.querySelector('[aria-label="Add provider"]'));
    await sendEsc(focusedEl);
    assert.equal(header.querySelector('[aria-label="Add provider"]'), null);
    assert.equal(focusedEl, addTrigger());

    // 4. Adding the last missing provider removes + trigger and falls back focus to Providers button.
    await act(async () => addTrigger().click());
    await act(async () => header.querySelector('[aria-label="Add provider"] .pri-sm').click());
    assert.equal(addTrigger(), null);
    assert.equal(focusedEl, header.querySelector(".header-providers button"));

    // 5. Removing all active providers removes Providers trigger and falls back focus to + Provider.
    for (const id of [10, 21, 22]) {
      if (!header.querySelector("#providers-menu")) {
        await act(async () => header.querySelector(".header-providers button").click());
      }
      const removeBtn = Array.from(header.querySelectorAll("#providers-menu .prov-pop-foot button"))
        .find((b) => b.textContent.includes("Remove"));
      await act(async () => removeBtn.click());
      if (id === 10) await sendEsc(header.querySelector("#providers-menu"));
    }
    assert.equal(header.querySelector(".header-providers button"), null);
    assert.equal(focusedEl, addTrigger());
  } finally {
    await act(async () => root.unmount());
    client.clear();
  }
});

test("chat scrolls independently and contains absolutely positioned screen-reader labels", () => {
  const scroll = ruleBody(".scroll");
  assert.match(scroll, /position:\s*relative;/);
  assert.match(scroll, /min-height:\s*0;/);
  assert.match(scroll, /overflow-y:\s*auto;/);
});

test("popups outside a scroller scroll by themselves because the window is clipped", () => {
  const css = readStylesCss();
  // Strip comments, then read every "selectors { body }" pair, including selector lists over several lines.
  const pairs = Array.from(css.replace(/\/\*[\s\S]*?\*\//g, "").matchAll(/([^{}]+)\{([^{}]*)\}/g));
  const rules = (selector) => pairs
    .filter(([, names]) => names.split(",").map((part) => part.trim()).includes(selector))
    .map(([, , body]) => body).join(";");

  assert.match(rules(".app"), /overflow:\s*clip/);
  for (const selector of ["html", "body"]) assert.match(rules(selector), /overscroll-behavior:\s*none/, selector);
  for (const selector of [".popover", ".canvas-bar .menu", ".header-add .prov-pop", ".header-providers .prov-pop"]) {
    assert.match(rules(selector), /max-height:/, selector);
    assert.match(rules(selector), /overflow-y:\s*auto/, selector);
  }
});

test("Room confirms Full access for all eligible writers, handles grant errors, and revokes back to base mode", async (t) => {
  const { window, document } = parseHTML("<html><body><div id='root'></div></body></html>");
  document.oninput = null;
  window.HTMLElement.prototype.scrollIntoView = () => {};
  const storage = new Map();
  const localStorage = {
    getItem: (key) => storage.get(key) ?? null,
    setItem: (key, value) => storage.set(key, String(value)),
    removeItem: (key) => storage.delete(key),
  };
  class ResizeObserver { observe() {} disconnect() {} }
  for (const [name, value] of Object.entries({ window, document, localStorage, ResizeObserver, IS_REACT_ACT_ENVIRONMENT: true })) {
    const descriptor = Object.getOwnPropertyDescriptor(globalThis, name);
    Object.defineProperty(globalThis, name, { configurable: true, writable: true, value });
    t.after(() => {
      if (descriptor) Object.defineProperty(globalThis, name, descriptor);
      else delete globalThis[name];
    });
  }

  let mode = "auto";
  let fullAccessSession = false;
  let postAttempts = 0;
  let deleteCalls = 0;
  const requests = [];
  window.__TAURI_INTERNALS__ = {
    invoke(command, { method, path, body }) {
      assert.equal(command, "api");
      if (path === "/rooms/demo") {
        return Promise.resolve({
          room: { name: "Demo", folder: "/repo/strix", flow: "roles", permission_mode: mode },
          base_permission_mode: "auto",
          full_access_session: fullAccessSession,
          full_access_eligible_member_ids: [7, 8],
          members: [
            { id: 7, label: "Codex", app: "codex", role: "Coder", status: "idle", observer: false, launched: true, writer: true, asleep: false, master: true, labels: [] },
            { id: 8, label: "Claude", app: "claude_code", role: "Coder", status: "idle", observer: false, launched: true, writer: true, asleep: false, master: false, labels: [] },
          ],
          handoffs: [],
          permission_mode_limits: {},
        });
      }
      if (method === "POST" && path === "/rooms/demo/permission-mode") {
        requests.push({ method, body });
        if (++postAttempts === 1) return Promise.reject(new Error("Full access unavailable for this room"));
        mode = "full_access";
        fullAccessSession = true;
        return Promise.resolve({ permission_mode: "full_access" });
      }
      if (method === "DELETE" && path === "/rooms/demo/permission-mode") {
        deleteCalls += 1;
        mode = "auto";
        fullAccessSession = false;
        return Promise.resolve({ permission_mode: "auto" });
      }
      if (path.endsWith("/env")) return Promise.resolve(null);
      return Promise.resolve([]);
    },
  };

  const server = await createServer({
    configFile: false,
    optimizeDeps: { noDiscovery: true },
    server: { middlewareMode: true, watch: null, ws: false },
  });
  t.after(() => server.close());
  const { default: Room } = await server.ssrLoadModule("/src/components/workspace/Room.tsx");
  const { createRoot } = await import("react-dom/client");
  const client = new QueryClient();
  const root = createRoot(document.getElementById("root"));
  notifyManager.setScheduler(queueMicrotask);
  t.after(() => notifyManager.setScheduler((callback) => setTimeout(callback, 0)));

  const menu = () => document.querySelector('[aria-haspopup="menu"]');
  const clickFullAccessAndConfirm = async () => {
    await act(async () => menu().click());
    const fullAccess = Array.from(document.querySelectorAll('[role="menuitemradio"]'))
      .find((item) => item.textContent.startsWith("Full access"));
    await act(async () => fullAccess.click());
    const enable = Array.from(document.querySelectorAll("button"))
      .find((button) => button.textContent === "Enable Full access");
    await act(async () => enable.click());
  };

  try {
    await act(async () => root.render(createElement(QueryClientProvider, { client },
      createElement(Room, { code: "demo", key: "demo", onOpenRoles() {} }),
    )));
    await clickFullAccessAndConfirm();
    assert.match(document.querySelector('[role="alert"]').textContent, /Full access unavailable/);
    assert.equal(menu().getAttribute("aria-label"), "Permission mode: Auto");

    await clickFullAccessAndConfirm();
    assert.deepEqual(requests[1], {
      method: "POST",
      body: { permission_mode: "full_access", confirm_full_access: true },
    });
    assert.equal(menu().getAttribute("aria-label"), "Permission mode: Full access");
    assert.equal(document.querySelector('[role="alert"]'), null);

    await act(async () => menu().click());
    const revoke = Array.from(document.querySelectorAll("button"))
      .find((button) => button.textContent === "Revoke Full access");
    await act(async () => revoke.click());
    assert.equal(deleteCalls, 1);
    assert.equal(menu().getAttribute("aria-label"), "Permission mode: Auto");
  } finally {
    await act(async () => root.unmount());
    client.clear();
  }
});
