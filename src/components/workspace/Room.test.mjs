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
    ResizeObserver: class { observe() {} unobserve() {} disconnect() {} },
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
  let demoMode = null;
  let attempts = 0;
  window.__TAURI_INTERNALS__ = {
    invoke(command, { method, path, body }) {
      assert.equal(command, "api");
      if (path === "/rooms/demo" || path === "/rooms/other") {
        return Promise.resolve({
          room: { name: "Demo", folder: null, permission_mode: path === "/rooms/demo" ? demoMode : null },
          members: [],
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
    createElement(Room, { code, key: code }),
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
    assert.equal(menu().getAttribute("aria-label"), "Permission mode: Legacy settings");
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
    assert.equal(menu().getAttribute("aria-label"), "Permission mode: Legacy settings");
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
    ResizeObserver: class { observe() {} unobserve() {} disconnect() {} },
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
          room: { name: "Demo", folder: "project", permission_mode: "auto" },
          members: [],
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
      createElement(Room, { code: "demo", header }),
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

test("an artboard mentioned in chat opens in Canvas, and reopening Canvas from the header does not jump back", async (t) => {
  const { window, document } = parseHTML("<html><body><div id='header'></div><div id='root'></div></body></html>");
  document.oninput = null;
  window.HTMLElement.prototype.scrollIntoView = () => {};
  // linkedom has no layout: the virtualized timeline needs a viewport and row heights to mount rows.
  Object.defineProperties(window.HTMLElement.prototype, {
    offsetHeight: { configurable: true, get: () => 40 },
    offsetWidth: { configurable: true, get: () => 600 },
    offsetLeft: { configurable: true, get: () => 0 },
    offsetTop: { configurable: true, get: () => 0 },
    clientWidth: { configurable: true, get: () => 600 },
    clientHeight: { configurable: true, get: () => 800 },
  });
  window.HTMLElement.prototype.getBoundingClientRect = () => ({ left: 0, top: 0, right: 600 });
  window.matchMedia = () => ({ matches: true });
  const globals = {
    window,
    document,
    IS_REACT_ACT_ENVIRONMENT: true,
    ResizeObserver: class { observe() {} unobserve() {} disconnect() {} },
    getComputedStyle: () => ({ minWidth: "320px" }),
    localStorage: { getItem: () => null, setItem() {}, removeItem() {} },
  };
  for (const [name, value] of Object.entries(globals)) {
    const descriptor = Object.getOwnPropertyDescriptor(globalThis, name);
    Object.defineProperty(globalThis, name, { configurable: true, writable: true, value });
    t.after(() => {
      if (descriptor) Object.defineProperty(globalThis, name, descriptor);
      else delete globalThis[name];
    });
  }
  const login = ".strix/canvas/Flow/Login.html";
  const messages = [
    { id: 1, from: "You", kind: "chat", created_at: 1, body: `Please review ${login}` },
    {
      id: 2, from: "Codex", kind: "chat", created_at: 2,
      body: `Done: \`${login}\` and [the other one](.strix/canvas/Flow/Other.html).`,
    },
  ];
  const board = (file) => ({ file, width: 100, height: 100 });
  window.__TAURI_INTERNALS__ = {
    convertFileSrc: () => "about:blank",
    invoke(command, { path }) {
      assert.equal(command, "api");
      if (path === "/rooms/demo") {
        return Promise.resolve({
          room: { name: "Demo", folder: "C:\\proj", permission_mode: "auto" },
          members: [],
        });
      }
      if (path === "/rooms/demo/canvas") {
        return Promise.resolve({
          version: 1,
          pages: [
            { name: "Home", boards: [board("index.html")] },
            { name: "Flow", boards: [board("Login.html"), board("Other.html")] },
          ],
        });
      }
      if (path === "/rooms/demo/messages?after=0") return Promise.resolve(messages);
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
  const chip = (scope, label) => [...scope.querySelectorAll("button.file-chip")].find((node) => node.textContent === label);
  const shown = () => [
    rootEl.querySelector(".canvas-pages button").textContent,
    [...rootEl.querySelectorAll("button")].find((node) => node.textContent.includes("Run")).getAttribute("title"),
  ];

  try {
    await act(async () => root.render(createElement(QueryClientProvider, { client },
      createElement(Room, { code: "demo", header }),
    )));
    assert.equal(rootEl.querySelector(".canvas"), null);
    const user = rootEl.querySelector(".me .msg-body");
    const reply = rootEl.querySelector(".them .reply-content");
    assert.deepEqual([...user.querySelectorAll("button")].map((node) => node.textContent), ["Flow/Login.html"]);
    assert.deepEqual([...reply.querySelectorAll("button.file-chip")].map((node) => node.textContent),
      ["Flow/Login.html", "Flow/Other.html"]);

    await act(async () => chip(reply, "Flow/Login.html").click());
    assert.ok(rootEl.querySelector(".canvas"));
    assert.deepEqual(shown(), ["Flow", "Run Login.html: try it interactively"]);

    await act(async () => chip(reply, "Flow/Other.html").click());
    assert.deepEqual(shown(), ["Flow", "Run Other.html: try it interactively"]);
    await act(async () => chip(user, "Flow/Login.html").click());
    assert.deepEqual(shown(), ["Flow", "Run Login.html: try it interactively"]);

    // The mention is forgotten on close, so the header shows the canvas as it opens by default.
    await act(async () => header.querySelector('[aria-label="Close canvas"]').click());
    assert.equal(rootEl.querySelector(".canvas"), null);
    await act(async () => header.querySelector('[aria-label="Open canvas"]').click());
    assert.deepEqual(shown(), ["Home", "Run index.html: try it interactively"]);

    // Clicking again after closing still selects the artboard.
    await act(async () => chip(reply, "Flow/Other.html").click());
    assert.deepEqual(shown(), ["Flow", "Run Other.html: try it interactively"]);
  } finally {
    await act(async () => root.unmount());
    client.clear();
  }
});

test("Room renders compact breadcrumb header and the provider menu", async (t) => {
  const { window, document } = parseHTML("<html><body><div id='header'></div><div id='root'></div></body></html>");
  document.oninput = null;
  window.HTMLElement.prototype.scrollIntoView = () => {};
  window.HTMLElement.prototype.getBoundingClientRect = () => ({ left: 0, top: 0, right: 800, bottom: 600 });
  const storage = new Map();
  const globals = {
    window,
    document,
    IS_REACT_ACT_ENVIRONMENT: true,
    ResizeObserver: class { observe() {} unobserve() {} disconnect() {} },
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
      id: 10, label: "Codex", app: "codex", status: "waiting",
      launched: true, model: "gpt-5.4", effort: "high", wake_error: null, writer: true,
      master: true, labels: [labels[0], labels[1]],
    },
    {
      id: 11, label: "Antigravity", app: "antigravity", status: "offline",
      launched: true, model: "gemini-4-neon-high", effort: null, wake_error: null, writer: false,
      master: false, labels: [labels[2]],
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
            permission_mode: null, project: "strix", folder: "/repo/strix",
            pending_permissions: 0, project_id: 1, pinned: false,
          },
          members,
          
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
          status: "waiting", launched: true,
          model: body.model, effort: body.effort, wake_error: null, writer: false,
          master: false,
          labels: labels.filter((l) => body.label_ids.includes(l.id)),
        };
        members = [...members, added];
        return Promise.resolve({ id: added.id });
      }
      if (path.endsWith("/env")) {
        return Promise.resolve({
          room: "lab", project: "strix", folder: "/repo/strix", project_id: 1,
          pending_permissions: 0, git: { branch: "main", upstream: null, ahead: 0, behind: 0, dirty: 0, repo: null, checked_at: 1 },
          members: [], agents: members.length, agents_connected: members.length,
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
      createElement(Room, { code: "lab", header, onOpenConnections() {} }),
    )));

    // Compact breadcrumb header & no separate provider strip/grid.
    assert.equal(header.querySelector(".crumb-folder").textContent, "strix");
    assert.equal(header.querySelector(".crumb-title").textContent, "Compact room header");
    assert.equal(rootEl.querySelector(".members-strip"), null);
    assert.equal(rootEl.querySelector(".members-grid"), null);
    assert.ok(header.querySelector('[aria-label^="Open room info"]').classList.contains("icon-btn-sm"));
    assert.ok(header.querySelector('[aria-label="Open canvas"]').classList.contains("icon-btn-sm"));
    const trigger = () => header.querySelector(".header-providers .prov-stack");
    assert.equal(trigger().getAttribute("aria-label"), "Providers: Codex (Master), Antigravity. not added: Claude");
    assert.equal(trigger().querySelectorAll(".prov-badge").length, 2);
    assert.ok(trigger().querySelector(".prov-stack-item.is-add"));

    // Open the menu: one row per provider, including the one that can be added.
    await act(async () => trigger().click());
    const menu = header.querySelector("#providers-menu");
    assert.ok(menu);
    const rows = () => Array.from(menu.querySelectorAll(".prov-line"));
    const row = (name) => rows().find((b) => b.querySelector(".prov-line-name").textContent === name);
    const buttons = () => Array.from(menu.querySelectorAll(".prov-body button"));
    const button = (text) => buttons().find((b) => b.textContent === text);
    assert.deepEqual(rows().map((b) => b.querySelector(".prov-line-name").textContent), ["Codex", "Antigravity", "Claude"]);
    assert.equal(menu.querySelector(".prov-body"), null);
    await act(async () => row("Antigravity").click());

    // Turn Testing on from the label menu.
    const moreLabels = () => menu.querySelector(".lab-sm.is-add");
    await act(async () => moreLabels().click());
    const testing = Array.from(menu.querySelectorAll(".lab-menu [role='option']")).find((o) => o.textContent === "Testing");
    await act(async () => testing.click());
    assert.ok(calls.some((c) => c.path === "/members/11/labels" && c.body.label_ids.includes(4)));

    // Escape closes only the label menu.
    await act(async () => moreLabels().click());
    await act(async () => {
      menu.querySelector(".lab-menu").dispatchEvent(
        Object.assign(new window.Event("keydown", { bubbles: true, cancelable: true }), { key: "Escape" }),
      );
    });
    assert.equal(header.querySelector(".lab-menu"), null);
    assert.ok(header.querySelector("#providers-menu"));

    // Make Antigravity Master and resume offline session.
    await act(async () => button("Make Master").click());
    assert.ok(calls.some((c) => c.path === "/rooms/lab/master" && c.body.member_id === 11));
    await act(async () => button("Resume").click());
    assert.ok(calls.some((c) => c.path === "/members/11/resume"));

    // Change effort with the compact select.
    const effort = menu.querySelector(".prov-selects .prov-effort select");
    await act(async () => {
      Object.defineProperty(effort, "value", { configurable: true, get: () => "low" });
      effort.dispatchEvent(new window.Event("change", { bubbles: true }));
    });
    assert.ok(calls.some((c) => c.path === "/members/11/labels" && c.body.model === "gemini-4-neon-low"));

    // Remove Antigravity: the menu stays open and offers it again.
    await act(async () => button("Remove").click());
    assert.ok(calls.some((c) => c.path === "/members/11/remove"));
    assert.deepEqual(rows().map((b) => b.classList.contains("is-missing")), [false, true, true]);

    // Add Claude from its row.
    await act(async () => row("Claude").click());
    await act(async () => button("Add Claude").click());
    assert.ok(calls.some((c) => c.path === "/rooms/lab/agents" && c.body.provider === "claude"));
    assert.equal(row("Claude").classList.contains("is-missing"), false);

    await act(async () => {
      menu.dispatchEvent(Object.assign(new window.Event("keydown", { bubbles: true, cancelable: true }), { key: "Escape" }));
    });
    assert.equal(header.querySelector("#providers-menu"), null);

    // The Agents row of Room info opens the provider menu and leaves the panel open.
    await act(async () => header.querySelector('[aria-label^="Open room info"]').click());
    const agentsRow = Array.from(rootEl.querySelectorAll(".side-panel button")).find((b) => b.title === "Open the providers menu");
    await act(async () => agentsRow.click());
    assert.ok(header.querySelector("#providers-menu"));
    assert.ok(rootEl.querySelector(".side-panel"));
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

test("Header popovers avoid fixed-backdrop traps, stay below modal scrim, and keep provider menu focus/Escape", async (t) => {
  assert.doesNotMatch(ruleBody(".header-providers"), /\btransform\s*:/, ".header-providers must not trap fixed .backdrop");
  assert.doesNotMatch(ruleBody(".header-providers .prov-pop"), /\btransform\s*:/, "the label menu uses fixed coordinates");
  assert.doesNotMatch(ruleBody(".app-header"), /\bz-index\s*:/, ".app-header must stay below .scrim");
  const zIndexOf = (selector) => {
    const m = ruleBody(selector).match(/\bz-index\s*:\s*(\d+)/);
    return m ? Number(m[1]) : null;
  };
  const scrimZ = zIndexOf(".scrim");
  assert.ok(scrimZ !== null);
  for (const layer of [".backdrop", ".compact-pill", ".prov-pop", ".lab-menu"]) {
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
    ResizeObserver: class { observe() {} unobserve() {} disconnect() {} },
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
      id: 10, label: "Codex", app: "codex", status: "waiting",
      launched: true, model: "gpt-5.1-codex-max", effort: "high", wake_error: null, writer: true,
      master: true, labels: [labels[0], labels[1]],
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
            permission_mode: null, project: "strix", folder: "/repo/strix",
            pending_permissions: 0, project_id: 1, pinned: false,
          },
          members,
          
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
          status: "waiting", launched: true,
          model: body.model, effort: body.effort, wake_error: null, writer: false,
          master: false, labels: [],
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
      createElement(Room, { code: "lab", header, onOpenConnections() {} }),
    )));

    const trigger = () => header.querySelector(".header-providers .prov-stack");
    const menu = () => header.querySelector("#providers-menu");
    const row = (name) => Array.from(menu().querySelectorAll(".prov-line"))
      .find((b) => b.querySelector(".prov-line-name").textContent === name);
    const button = (text) => Array.from(menu().querySelectorAll(".prov-body button")).find((b) => b.textContent === text);

    // 1. Backdrop click & trigger toggle close the menu.
    await act(async () => trigger().click());
    assert.ok(menu());
    await act(async () => header.querySelector(".header-providers .backdrop").click());
    assert.equal(menu(), null);
    await act(async () => trigger().click());
    await act(async () => trigger().click());
    assert.equal(menu(), null);

    // 2. Opening moves focus inside, so Escape closes and returns focus.
    await act(async () => trigger().click());
    assert.ok(menu().contains(focusedEl), "the menu should focus inside on open");
    await sendEsc(focusedEl);
    assert.equal(menu(), null);
    assert.equal(focusedEl, trigger());

    // 3. Escape closes the label menu first, then the provider menu.
    await act(async () => trigger().click());
    await act(async () => row("Claude").click());
    await act(async () => menu().querySelector(".lab-sm.is-add").click());
    assert.ok(menu().querySelector(".lab-menu"));
    await sendEsc(focusedEl);
    assert.equal(menu().querySelector(".lab-menu"), null);
    assert.ok(menu());

    // A Codex name ending in an effort word is the model itself.
    assert.equal(row("Codex").querySelector(".prov-line-sub").textContent, "Planning · Code · gpt-5.1-codex-max");

    // Cancel drops the draft and keeps focus on the row, so Escape still works.
    const codeChip = () => Array.from(menu().querySelectorAll(".lab-sm[aria-pressed]")).find((b) => b.textContent === "Code");
    await act(async () => codeChip().click());
    assert.equal(codeChip().getAttribute("aria-pressed"), "true");
    await act(async () => button("Cancel").click());
    assert.equal(focusedEl, row("Claude"));
    await act(async () => row("Claude").click());
    assert.equal(codeChip().getAttribute("aria-pressed"), "false");

    // Escape closes even when focus has fallen out of the menu.
    await sendEsc(document.body);
    assert.equal(menu(), null);
    await act(async () => trigger().click());
    await act(async () => row("Claude").click());

    // 4. Adding and removing keep focus in the menu, whose row is replaced.
    await act(async () => button("Add Claude").click());
    assert.equal(focusedEl, menu());
    await act(async () => row("Claude").click());
    await act(async () => button("Remove").click());
    assert.equal(focusedEl, menu());

    // 5. With no provider left the trigger stays, offering all three.
    await act(async () => row("Codex").click());
    await act(async () => button("Remove").click());
    assert.equal(trigger().querySelectorAll(".prov-badge").length, 0);
    assert.equal(menu().querySelectorAll(".prov-line.is-missing").length, 3);
    await sendEsc(menu());
    assert.equal(focusedEl, trigger());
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
  for (const selector of [".canvas-bar .menu", ".header-providers .prov-pop"]) {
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
  class ResizeObserver { observe() {} unobserve() {} disconnect() {} }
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
          room: { name: "Demo", folder: "/repo/strix", permission_mode: mode },
          base_permission_mode: "auto",
          full_access_session: fullAccessSession,
          full_access_eligible_member_ids: [7, 8],
          members: [
            { id: 7, label: "Codex", app: "codex", status: "idle", launched: true, writer: true, master: true, labels: [] },
            { id: 8, label: "Claude", app: "claude_code", status: "idle", launched: true, writer: true, master: false, labels: [] },
          ],
          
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
      createElement(Room, { code: "demo", key: "demo" }),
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

test("Apply now restarts the outdated turn, and choosing Auto continues a Full access turn", async (t) => {
  const { window, document } = parseHTML("<html><body><div id='root'></div></body></html>");
  document.oninput = null;
  window.HTMLElement.prototype.scrollIntoView = () => {};
  const storage = new Map();
  const localStorage = {
    getItem: (key) => storage.get(key) ?? null,
    setItem: (key, value) => storage.set(key, String(value)),
    removeItem: (key) => storage.delete(key),
  };
  class ResizeObserver { observe() {} unobserve() {} disconnect() {} }
  for (const [name, value] of Object.entries({ window, document, localStorage, ResizeObserver, IS_REACT_ACT_ENVIRONMENT: true })) {
    const descriptor = Object.getOwnPropertyDescriptor(globalThis, name);
    Object.defineProperty(globalThis, name, { configurable: true, writable: true, value });
    t.after(() => {
      if (descriptor) Object.defineProperty(globalThis, name, descriptor);
      else delete globalThis[name];
    });
  }

  const APPLY = "/rooms/demo/permission-mode/apply";
  let detail = { permission_mode: "full_access", outdated_mode_member_id: 7, outdated_mode: null, full_access_turn: false };
  let pendingApply = Promise.withResolvers();
  const posts = [];
  window.__TAURI_INTERNALS__ = {
    invoke(command, { method, path, body }) {
      assert.equal(command, "api");
      if (path === "/rooms/demo") {
        const { permission_mode, ...rest } = detail;
        return Promise.resolve({
          room: { name: "Demo", folder: "/repo/strix", permission_mode },
          base_permission_mode: "auto",
          full_access_session: permission_mode === "full_access",
          full_access_eligible_member_ids: [7],
          ...rest,
          members: [
            { id: 7, label: "Claude", app: "claude_code", status: "working", launched: true, writer: true, master: true, labels: [] },
          ],
        });
      }
      if (method === "POST") {
        posts.push({ path, body });
        if (path === APPLY) return pendingApply.promise;
        detail = { permission_mode: "auto", outdated_mode_member_id: null, outdated_mode: null, full_access_turn: false };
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

  const hint = () => document.querySelector(".apply-mode");
  const button = () => hint().querySelector("button");
  const reload = () => act(async () => { await client.refetchQueries({ queryKey: ["room", "demo", "detail"] }); });
  const settle = async (result) => {
    await act(async () => {
      if (result instanceof Error) pendingApply.reject(result);
      else pendingApply.resolve(result);
    });
    pendingApply = Promise.withResolvers();
  };

  try {
    await act(async () => root.render(createElement(QueryClientProvider, { client },
      createElement(Room, { code: "demo", key: "demo" }),
    )));
    assert.match(hint().textContent, /^Claude is still running in the earlier settings\./);
    detail = { ...detail, outdated_mode: "auto" };
    await reload();
    assert.match(hint().textContent, /^Claude is still running in Auto\./);
    assert.equal(button().textContent, "Apply now");
    assert.equal(document.getElementById(button().getAttribute("aria-describedby")).textContent,
      "Stops the current step and continues in the same session.");
    assert.doesNotMatch(document.querySelector(".composer").textContent, /apply to the next turn/);

    // One request at a time, and a failure keeps the button.
    await act(async () => button().click());
    assert.equal(button().textContent, "Applying…");
    assert.equal(button().disabled, true);
    await act(async () => button().click());
    assert.deepEqual(posts, [{ path: APPLY, body: null }]);
    await settle(new Error("The Hub is busy"));
    assert.match(document.querySelector(".composer-hint.err").textContent, /The Hub is busy/);
    assert.equal(button().textContent, "Apply now");
    assert.equal(button().disabled, false);

    // The turn ended first: nothing restarts, and the reloaded room drops the hint and the error.
    await act(async () => button().click());
    assert.equal(document.querySelector(".composer-hint.err"), null);
    detail = { ...detail, outdated_mode_member_id: null, outdated_mode: null, full_access_turn: true };
    await settle({ restarted: false });
    assert.equal(hint(), null);
    assert.equal(document.querySelector(".composer-hint"), null, "Ending Full access reaches the running turn");

    // Auto continues the Full access turn instead of stopping it for good.
    await act(async () => document.querySelector('[aria-haspopup="menu"]').click());
    const auto = document.querySelector('[role="menuitemradio"]');
    assert.match(auto.textContent, /Stops the current step and continues in Auto\./);
    await act(async () => auto.click());
    assert.deepEqual(posts.at(-1), {
      path: "/rooms/demo/permission-mode",
      body: { permission_mode: "auto", continue_turn: true },
    });
    assert.match(document.querySelector(".composer-hint").textContent, /apply to the next turn/);
  } finally {
    await act(async () => root.unmount());
    client.clear();
  }
});

test("the settings menu opens leftward from its button despite the later generic .menu rule", () => {
  // canvas.css loads after shell.css and sets .menu { left: 0 }, so one class alone would lose.
  const menu = ruleBody(".menu.settings-menu");
  assert.match(menu, /left:\s*auto;/);
  assert.match(menu, /right:\s*0;/);
  assert.doesNotMatch(readStylesCss(), /(?:^|\n)\.settings-menu\s*\{/, "a single-class rule would be overridden by .menu");
});
