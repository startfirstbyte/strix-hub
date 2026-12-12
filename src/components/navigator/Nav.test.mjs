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
  const { default: Nav } = await server.ssrLoadModule("/src/components/navigator/Nav.tsx");
  const { createRoot } = await import("react-dom/client");
  const root = createRoot(document.getElementById("root"));
  const rooms = ["Pinned room", "Older room", "New activity"].map((name, index) => ({
    name, code: String(index), project_id: 1, project: "strix", pinned: index === 0, pending_permissions: 0
  }));
  const render = ordered => act(() => root.render(createElement(Nav, {
    rooms: ordered, view: { kind: "room", code: "1" }, onView() {}, onPin: async () => {}
  })));
  try {
    await render(rooms);
    await render([rooms[0], rooms[2], rooms[1]]);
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
    await act(() => document.querySelector('[aria-label="Collapse sidebar"]').click());
    assert.equal(document.querySelector('[role="separator"]'), null);
    assert.equal(document.querySelector(".nav-item").getAttribute("aria-label"), "Pinned room");
    await act(() => document.querySelector('[aria-label="Expand sidebar"]').click());
    assert.equal(document.querySelector("nav").style.flexBasis, width);
    assert.equal(document.querySelector(".nav-project").getAttribute("aria-expanded"), "false");
    await render([{ ...rooms[0], pinned: false, project_id: null, project: null }, rooms[1]]);
    assert.deepEqual(Array.from(document.querySelectorAll(".nav-project"), group => group.textContent),
      ["No folder", "strix"]);
    assert.ok(document.querySelector('[aria-label="Resize sidebar"]'));
  } finally {
    await act(() => root.unmount());
  }
});
