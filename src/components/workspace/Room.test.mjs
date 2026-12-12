import assert from "node:assert/strict";
import { test } from "node:test";
import { notifyManager, QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { parseHTML } from "linkedom";
import { act, createElement } from "react";
import { createServer } from "vite";

test("a pending permission-mode save blocks Send across room navigation and preserves the draft on failure", async (t) => {
  const { window, document } = parseHTML("<html><body><div id='root'></div></body></html>");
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
  window.__TAURI_INTERNALS__ = {
    invoke(command, { method, path, body }) {
      assert.equal(command, "api");
      if (path === "/rooms/demo" || path === "/rooms/other") {
        return Promise.resolve({
          room: { name: "Demo", folder: null, flow: "roles", permission_mode: "auto" },
          members: [], handoffs: [], permission_mode_limits: {},
        });
      }
      if (method === "POST") {
        assert.equal(path, "/rooms/demo/permission-mode", "The pending draft is never sent during the save");
        assert.deepEqual(body, { permission_mode: "manual" });
        return pendingSave.promise;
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
    const manual = Array.from(document.querySelectorAll('[role="menuitemradio"]'))
      .find((item) => item.textContent.startsWith("Manual"));
    await act(async () => manual.click());
    assert.ok(send().disabled);
    await openRoom("other");
    assert.equal(send().disabled, false);
    await openRoom("demo");
    assert.equal(storage.get("strix.draft.demo"), "Please keep this draft.");
    assert.ok(send().disabled);
    await act(async () => pendingSave.reject(new Error("Permission mode could not be saved")));
    assert.equal(menu().getAttribute("aria-label"), "Permission mode: Auto");
    assert.equal(document.querySelector("textarea").value, "Please keep this draft.");
    assert.equal(storage.get("strix.draft.demo"), "Please keep this draft.");
    assert.match(document.querySelector('[role="alert"]').textContent, /Permission mode could not be saved/);
    assert.equal(send().disabled, false);
  } finally {
    await act(async () => root.unmount());
    client.clear();
  }
});
