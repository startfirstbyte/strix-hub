import assert from "node:assert/strict";
import { after, before, test } from "node:test";
import { notifyManager, QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { parseHTML } from "linkedom";
import { act, createElement } from "react";
import { createServer } from "vite";

const { window, document } = parseHTML("<html><body><div id='root'></div></body></html>");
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
  window, document, IS_REACT_ACT_ENVIRONMENT: true,
  ResizeObserver: class { observe() {} unobserve() {} disconnect() {} },
  getComputedStyle: () => ({ minWidth: "320px" }),
  localStorage: { getItem: () => null, setItem() {}, removeItem() {} },
};
const previous = new Map();
let server, Room, createRoot;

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
  ({ default: Room } = await server.ssrLoadModule("/src/components/workspace/Room.tsx"));
  ({ createRoot } = await import("react-dom/client"));
  notifyManager.setScheduler(queueMicrotask);
});

after(async () => {
  notifyManager.setScheduler((callback) => setTimeout(callback, 0));
  await server?.close();
  for (const [name, descriptor] of previous) {
    if (descriptor) Object.defineProperty(globalThis, name, descriptor);
    else delete globalThis[name];
  }
});

const waiting = {
  member_id: 1, label: "Claude", reason: "busy", message_id: 2, preview: "fix it",
  send_now: false, answering: false, replied: false, blocked_room: "Checkout",
};

/** Mount a room of the Hub that `answers` describe. Returns the paths it was asked for. */
async function mountRoom(t, { room, queued = [], messages = [], available = true, onOpenWorktree }) {
  const asked = [];
  window.__TAURI_INTERNALS__ = {
    convertFileSrc: () => "about:blank",
    invoke(_command, { path }) {
      asked.push(path);
      if (path === "/rooms/demo") {
        return Promise.resolve({
          room: { name: "Demo", permission_mode: "auto", folder: "C:\\shop", work_folder: null, ...room },
          members: [], queued,
        });
      }
      if (path.startsWith("/folders/worktree")) return Promise.resolve({ available, busy_room: null });
      if (path === "/rooms/demo/messages?after=0") return Promise.resolve(messages);
      if (path.endsWith("/env")) return Promise.resolve(null);
      return Promise.resolve([]);
    },
  };
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  const root = createRoot(document.getElementById("root"));
  t.after(async () => {
    await act(async () => root.unmount());
    client.clear();
  });
  await act(async () => root.render(createElement(QueryClientProvider, { client },
    createElement(Room, { code: "demo", header: null, onOpenWorktree }),
  )));
  return asked;
}

const offer = () => [...document.querySelectorAll("button")]
  .find((button) => button.textContent === "Open a room in a new worktree");

test("a waiting message offers a worktree of the project folder", async (t) => {
  const opened = [];
  await mountRoom(t, { queued: [waiting], onOpenWorktree: (folder) => opened.push(folder) });

  await act(async () => offer().click());

  assert.deepEqual(opened, ["C:\\shop"]);
});

test("a folder that cannot have a worktree gets no offer", async (t) => {
  await mountRoom(t, { queued: [waiting], available: false, onOpenWorktree: () => {} });

  assert.match(document.body.textContent, /editing in Checkout/);
  assert.equal(offer(), undefined);
});

test("a worktree room gets no offer and does not ask about its folder", async (t) => {
  const asked = await mountRoom(t, {
    room: { work_folder: "C:\\shop.worktrees\\ab12" }, queued: [waiting], onOpenWorktree: () => {},
  });

  assert.equal(offer(), undefined);
  assert.ok(!asked.some((path) => path.startsWith("/folders/worktree")));
});

test("an artboard path inside the worktree is a canvas link", async (t) => {
  const path = "C:\\shop.worktrees\\ab12\\.strix\\canvas\\Flow\\Login.html";
  await mountRoom(t, {
    room: { work_folder: "C:\\shop.worktrees\\ab12" },
    messages: [{ id: 1, from: "Codex", kind: "chat", created_at: 1, body: `Done: \`${path}\`` }],
  });

  const chips = [...document.querySelectorAll("button.file-chip")].map((button) => button.textContent);
  assert.deepEqual(chips, ["Flow/Login.html"]);
});
