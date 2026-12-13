import assert from "node:assert/strict";
import test from "node:test";
import { parseHTML } from "linkedom";
import { act, createElement } from "react";
import { createServer } from "vite";

test("sidebar preserves Hub order, renders each room once and restores expanded width", async (t) => {
  const { window, document } = parseHTML("<html><body><div id='root'></div></body></html>");
  class ResizeObserver { observe() {} disconnect() {} }
  const storage = new Map([["strix.sidebarWidth", "350"]]);
  for (const [name, value] of Object.entries({ window, document, ResizeObserver, IS_REACT_ACT_ENVIRONMENT: true,
    localStorage: { getItem: key => storage.get(key), setItem: (key, next) => storage.set(key, next) } })) {
    const descriptor = Object.getOwnPropertyDescriptor(globalThis, name);
    Object.defineProperty(globalThis, name, { configurable: true, writable: true, value });
    t.after(() => descriptor ? Object.defineProperty(globalThis, name, descriptor) : delete globalThis[name]);
  }
  const server = await createServer({ configFile: false, optimizeDeps: { noDiscovery: true },
    server: { middlewareMode: true, watch: null, ws: false } });
  t.after(() => server.close());
  const { default: Nav, AppHeader } = await server.ssrLoadModule("/src/components/navigator/Nav.tsx");
  const { createRoot } = await import("react-dom/client");
  const root = createRoot(document.getElementById("root"));
  const rooms = ["Pinned room", "Older room", "New activity"].map((name, index) => ({
    name, code: String(index), project_id: 1, project: "strix", pinned: index === 0, pending_permissions: 0
  }));
  let open = true;
  const render = ordered => root.render([
    createElement(AppHeader, { key: "header", open, onToggle() { open = !open; render(ordered); } }),
    createElement(Nav, {
      key: "nav", open, rooms: ordered, view: { kind: "room", code: "1" }, onView() {}, onPin: async () => {}
    })
  ]);
  try {
    await act(() => render(rooms));
    const nav = document.querySelector("nav");
    const toggle = document.querySelector("header .nav-toggle");
    assert.equal(toggle.getAttribute("aria-expanded"), "true");
    assert.equal(nav.hasAttribute("inert"), false);
    await act(() => render([rooms[0], rooms[2], rooms[1]]));
    assert.deepEqual(Array.from(document.querySelectorAll(".nav-item"), row => row.title),
      ["Pinned room", "New activity", "Older room"]);
    assert.equal(document.querySelector('[aria-current="page"]').title, "Older room");
    assert.equal(document.querySelector("select"), null);
    assert.deepEqual(Array.from(document.querySelectorAll(".nav-project"), group => group.textContent),
      ["Pinned", "strix"]);
    await act(() => document.querySelector(".nav-project").click());
    assert.equal(document.querySelectorAll(".nav-item").length, 2);
    const width = document.querySelector("nav").style.flexBasis;
    assert.match(width, /350px/);
    assert.equal(document.querySelector(".brand"), null);
    assert.equal(toggle.title, "Collapse sidebar");
    assert.ok(toggle.querySelector("svg"));
    await act(() => toggle.click());
    assert.equal(nav.hasAttribute("inert"), true);
    assert.match(nav.style.marginLeft, /-350px/);
    assert.equal(toggle.getAttribute("aria-expanded"), "false");
    await act(() => document.querySelector('[aria-label="Expand sidebar"]').click());
    assert.equal(toggle.getAttribute("aria-expanded"), "true");
    assert.equal(nav.hasAttribute("inert"), false);
    assert.equal(nav.style.flexBasis, width);
    assert.equal(document.querySelector(".nav-project").getAttribute("aria-expanded"), "false");
    await act(() => render([{ ...rooms[0], pinned: false, project_id: null, project: null }, rooms[1]]));
    assert.deepEqual(Array.from(document.querySelectorAll(".nav-project"), group => group.textContent),
      ["No folder", "strix"]);
    assert.ok(document.querySelector('[aria-label="Resize sidebar"]'));
  } finally {
    await act(() => root.unmount());
  }
});

test("sidebar splitter updates aria-valuemax when workspace min-width changes", async (t) => {
  const { window, document } = parseHTML("<html><body><div id='root'></div></body></html>");
  let minWidth = "320px";
  let onMutation = null;
  let observedMain = null;
  class ResizeObserver { observe() {} disconnect() {} }
  class MutationObserver {
    constructor(callback) { onMutation = callback; }
    observe(target, options) {
      observedMain = target;
      assert.equal(options.childList, true);
    }
    disconnect() { onMutation = null; observedMain = null; }
  }
  const globals = {
    window,
    document,
    ResizeObserver,
    MutationObserver,
    getComputedStyle: () => ({ minWidth }),
    IS_REACT_ACT_ENVIRONMENT: true,
  };
  for (const [name, value] of Object.entries(globals)) {
    const descriptor = Object.getOwnPropertyDescriptor(globalThis, name);
    Object.defineProperty(globalThis, name, { configurable: true, writable: true, value });
    t.after(() => descriptor ? Object.defineProperty(globalThis, name, descriptor) : delete globalThis[name]);
  }
  const rootEl = document.getElementById("root");
  Object.defineProperty(rootEl, "clientWidth", { get: () => 960 });

  const server = await createServer({ configFile: false, optimizeDeps: { noDiscovery: true },
    server: { middlewareMode: true, watch: null, ws: false } });
  t.after(() => server.close());
  const { default: Splitter } = await server.ssrLoadModule("/src/components/workspace/Splitter.tsx");
  const { createRoot } = await import("react-dom/client");
  const root = createRoot(rootEl);
  try {
    await act(() => root.render([
      createElement("nav", { key: "nav" }),
      createElement(Splitter, { key: "splitter", sidebar: true, onResize() {} }),
      createElement("main", { key: "main" }),
    ]));
    const nav = rootEl.querySelector("nav");
    const splitter = rootEl.querySelector('[role="separator"]');
    Object.defineProperty(nav, "offsetWidth", { get: () => 272 });
    Object.defineProperty(splitter, "offsetWidth", { get: () => 7 });
    assert.equal(observedMain, rootEl.querySelector("main"));

    await act(() => onMutation());
    assert.equal(splitter.getAttribute("aria-valuemax"), "420");

    minWidth = "687px";
    await act(() => onMutation());
    assert.equal(splitter.getAttribute("aria-valuemax"), "266");

    minWidth = "360px";
    await act(() => onMutation());
    assert.equal(splitter.getAttribute("aria-valuemax"), "420");
  } finally {
    await act(() => root.unmount());
  }
});
