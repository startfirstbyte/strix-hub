import assert from "node:assert/strict";
import test from "node:test";
import { parseHTML } from "linkedom";
import { act, createElement } from "react";
import { createServer } from "vite";
import { clearMocks, mockIPC, mockWindows } from "@tauri-apps/api/mocks";
import { emit, TauriEvent } from "@tauri-apps/api/event";

test("sidebar keeps room order when activity changes, renders each room once and restores expanded width", async (t) => {
  const { window, document } = parseHTML("<html><body><div id='root'></div></body></html>");
  class ResizeObserver { observe() {} disconnect() {} }
  // react-dom checks input event support once, when this first test loads it, and keeps the result for the file.
  // Without it, onChange falls back to a polyfill that linkedom cannot run.
  document.oninput = null;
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
  const { default: AppHeader } = await server.ssrLoadModule("/src/components/navigator/AppHeader.tsx");
  const { createRoot } = await import("react-dom/client");
  const root = createRoot(document.getElementById("root"));
  const rooms = ["Pinned room", "Older room", "New activity"].map((name, index) => ({
    id: index, name, code: String(index), project_id: 1, project: "strix", pinned: index === 0, pending_permissions: 0
  }));
  let open = true;
  const actions = [];
  // Browsers focus the first control before showModal returns, which fires focusin synchronously.
  window.HTMLElement.prototype.showModal = function () {
    this.setAttribute("open", "");
    this.querySelector("input, button").dispatchEvent(new window.Event("focusin", { bubbles: true }));
  };
  window.HTMLElement.prototype.close = function () { this.removeAttribute("open"); };
  window.HTMLInputElement.prototype.select = () => {};
  const render = ordered => root.render([
    createElement(AppHeader, { key: "header", open, onToggle() { open = !open; render(ordered); } }),
    createElement(Nav, {
      key: "nav", open, rooms: ordered, view: { kind: "room", code: "1" }, onView() {}, onPin: async () => {},
      onRename: async (...args) => actions.push(args), onDelete: async code => actions.push(code),
      onUpdateProject: async () => {}, onDeleteProject: async () => {}
    })
  ]);
  try {
    await act(() => render(rooms));
    const nav = document.querySelector("nav");
    const more = nav.querySelector('.nav-row [aria-haspopup="menu"]');
    // Pin and More sit in the overlay, so the name is the only in-flow item and keeps the row width.
    for (const row of nav.querySelectorAll(".nav-row")) {
      assert.deepEqual(Array.from(row.children, child => child.className), ["nav-item", "nav-row-actions"]);
      assert.equal(row.querySelectorAll(".nav-row-actions > button.nav-pin").length, 2);
    }
    let restored = false;
    more.focus = () => { restored = true; };
    const key = (target, key) => act(async () => {
      target.dispatchEvent(Object.assign(new window.Event("keydown", { bubbles: true }), { key }));
    });
    await key(more, "ArrowDown");
    const items = nav.querySelectorAll('[role="menuitem"]');
    assert.deepEqual(Array.from(items, item => item.textContent), ["Rename", "Delete"]);
    await key(items[0], "Escape");
    assert.ok(restored);
    assert.equal(nav.querySelector('[role="menu"]'), null);
    await act(() => more.click());
    await act(() => nav.querySelector('[role="menuitem"]').click());
    await key(nav.querySelector("dialog input"), "Enter");
    assert.deepEqual(actions, [["0", "Pinned room"]]);
    for (const confirm of [false, true]) {
      await act(() => more.click());
      await act(() => nav.querySelector(".room-delete").click());
      assert.match(nav.querySelector("dialog").textContent, /cannot be undone/);
      await act(async () => nav.querySelectorAll("dialog button")[Number(confirm)].click());
      assert.equal(actions.length, confirm ? 2 : 1);
    }
    assert.equal(actions[1], "0");
    const toggle = document.querySelector("header .nav-toggle");
    assert.equal(document.querySelector(".window-controls"), null);
    assert.equal(toggle.getAttribute("aria-expanded"), "true");
    assert.equal(nav.hasAttribute("inert"), false);
    await act(() => render([rooms[0], rooms[2], rooms[1]]));
    assert.deepEqual(Array.from(document.querySelectorAll(".nav-item"), row => row.title),
      ["Pinned room", "New activity", "Older room"]);
    assert.equal(document.querySelector('[aria-current="page"]').title, "Older room");
    assert.equal(document.querySelector("select"), null);
    // A pinned room stays in its project group, at the top, even when the Hub lists it later.
    assert.deepEqual(Array.from(document.querySelectorAll(".nav-project"), group => group.textContent),
      ["strix"]);
    await act(() => render([rooms[2], rooms[1], rooms[0]]));
    assert.deepEqual(Array.from(document.querySelectorAll(".nav-item"), row => row.title),
      ["Pinned room", "New activity", "Older room"]);
    await act(() => document.querySelector(".nav-project").click());
    assert.equal(document.querySelectorAll(".nav-item").length, 0);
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
      ["strix1", "General"]);
    assert.ok(document.querySelector('[aria-label="Resize sidebar"]'));
    await act(() => root.render(createElement(AppHeader, { open: true, previewWindow: true })));
    const preview = document.querySelector(".app-header > .window-controls:last-child");
    assert.equal(preview.querySelectorAll("button").length, 3);
    assert.ok(preview.querySelector('[aria-label="Maximize"] path[data-restore]'));
    await act(() => preview.querySelectorAll("button").forEach(button => button.click()));
  } finally {
    await act(() => root.unmount());
  }
});

async function loadNav(t, storage) {
  const { window, document } = parseHTML("<html><body><div id='root'></div></body></html>");
  class ResizeObserver { observe() {} disconnect() {} }
  for (const [name, value] of Object.entries({ window, document, ResizeObserver, IS_REACT_ACT_ENVIRONMENT: true,
    localStorage: { getItem: key => storage.get(key) ?? null, setItem: (key, next) => storage.set(key, next) } })) {
    const descriptor = Object.getOwnPropertyDescriptor(globalThis, name);
    Object.defineProperty(globalThis, name, { configurable: true, writable: true, value });
    t.after(() => descriptor ? Object.defineProperty(globalThis, name, descriptor) : delete globalThis[name]);
  }
  const server = await createServer({ configFile: false, optimizeDeps: { noDiscovery: true },
    server: { middlewareMode: true, watch: null, ws: false } });
  t.after(() => server.close());
  const { default: Nav } = await server.ssrLoadModule("/src/components/navigator/Nav.tsx");
  const { createRoot } = await import("react-dom/client");
  // Each call is a fresh mount, so it reads the stored state again.
  return async rooms => {
    const root = createRoot(document.getElementById("root"));
    await act(() => root.render(createElement(Nav, {
      open: true, view: { kind: "lobby" }, onView() {}, onPin: async () => {}, onRename: async () => {},
      onDelete: async () => {}, onUpdateProject: async () => {}, onDeleteProject: async () => {}, rooms
    })));
    return { document, unmount: () => act(() => root.unmount()) };
  };
}

const sidebarRoom = (code, project_id, project, pending_permissions = 0, pinned = false) =>
  ({ code, name: code, project_id, project, folder: null, pinned, pending_permissions });

test("sidebar keeps project and room order when the Hub reorders rooms by activity", async (t) => {
  const mount = await loadNav(t, new Map());
  const room = (id, project_id, project) => ({
    id, code: String(id), name: `Room ${id}`, project_id, project, pinned: false, pending_permissions: 0
  });
  const rooms = [room(1, 3, "web"), room(2, 1, "app 10"), room(3, null, null), room(4, 2, "App 2"), room(5, 3, "web")];
  const shown = document => ["nav-project-name", "nav-name"].map(name =>
    Array.from(document.querySelectorAll(`.${name}`), element => element.textContent));
  const expected = [["App 2", "app 10", "web", "General"], ["Room 4", "Room 2", "Room 5", "Room 1", "Room 3"]];
  for (const ordered of [rooms, rooms.toReversed(), [rooms[2], rooms[0], rooms[4], rooms[1], rooms[3]]]) {
    const { document, unmount } = await mount(ordered);
    try {
      assert.deepEqual(shown(document), expected);
    } finally {
      await unmount();
    }
  }
});

test("sidebar keeps collapsed project groups after a remount", async (t) => {
  const storage = new Map();
  const mount = await loadNav(t, storage);
  const rooms = [sidebarRoom("a", 1, "shop"), sidebarRoom("b", null, null)];
  let view = await mount(rooms);
  await act(() => view.document.querySelector(".nav-project").click());
  assert.equal(storage.get("strix.sidebarCollapsed"), '["1"]');
  await view.unmount();
  view = await mount(rooms);
  try {
    const [shop, unfiled] = view.document.querySelectorAll(".nav-project");
    assert.equal(shop.getAttribute("aria-expanded"), "false");
    assert.equal(unfiled.getAttribute("aria-expanded"), "true");
    assert.deepEqual(Array.from(view.document.querySelectorAll(".nav-item"), row => row.title), ["b"]);
    await act(() => shop.click());
    assert.equal(storage.get("strix.sidebarCollapsed"), "[]");
  } finally {
    await view.unmount();
  }
});

test("sidebar leaves groups expanded when the stored collapsed state is invalid", async (t) => {
  const storage = new Map();
  const mount = await loadNav(t, storage);
  for (const stored of ["not json", '{"a":1}', "null", "[1]"]) {
    storage.set("strix.sidebarCollapsed", stored);
    const view = await mount([sidebarRoom("a", 1, "shop")]);
    try {
      assert.equal(view.document.querySelector(".nav-project").getAttribute("aria-expanded"), "true", stored);
      assert.equal(view.document.querySelectorAll(".nav-item").length, 1, stored);
    } finally {
      await view.unmount();
    }
  }
});

test("a collapsed project group shows its room count and pending permission total", async (t) => {
  const mount = await loadNav(t, new Map());
  const view = await mount([sidebarRoom("a", 1, "shop", 2), sidebarRoom("b", 1, "shop", 3),
    sidebarRoom("c", 2, "api")]);
  try {
    const [api, shop] = view.document.querySelectorAll(".nav-project");
    const summary = header => [header.querySelector(".nav-count")?.textContent,
      header.querySelector(".badge")?.textContent, header.getAttribute("aria-label")];
    assert.deepEqual(summary(shop), [undefined, undefined, null]);
    await act(() => shop.click());
    await act(() => api.click());
    assert.deepEqual(summary(shop), ["2", "5", "shop, 5 waiting for permission"]);
    assert.deepEqual(summary(api), ["1", undefined, null]);
    await act(() => shop.click());
    assert.deepEqual(summary(shop), [undefined, undefined, null]);
  } finally {
    await view.unmount();
  }
});

test("sidebar marks only pinned rooms with a pin", async (t) => {
  const mount = await loadNav(t, new Map());
  const view = await mount([sidebarRoom("a", 1, "shop", 1, true), sidebarRoom("b", 1, "shop")]);
  try {
    const [pinned, other] = view.document.querySelectorAll(".nav-item");
    assert.ok(pinned.querySelector(".nav-title > .nav-pin-mark:first-child svg"));
    assert.equal(pinned.querySelector(".nav-pin-mark").getAttribute("aria-hidden"), "true");
    assert.equal(pinned.querySelector(".nav-name").textContent, "a");
    assert.equal(pinned.getAttribute("aria-label"), "a, 1 waiting for permission");
    assert.equal(other.querySelector(".nav-pin-mark"), null);
  } finally {
    await view.unmount();
  }
});

test("New room in the project menu opens the Lobby with that folder and is absent without one", async (t) => {
  const { window, document } = parseHTML("<html><body><div id='root'></div></body></html>");
  class ResizeObserver { observe() {} disconnect() {} }
  for (const [name, value] of Object.entries({ window, document, ResizeObserver, IS_REACT_ACT_ENVIRONMENT: true,
    localStorage: { getItem: () => null, setItem() {} } })) {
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
  const room = (code, project_id, project, folder, pinned = false) =>
    ({ code, name: code, project_id, project, folder, pinned, pending_permissions: 0 });
  const views = [];
  try {
    await act(() => root.render(createElement(Nav, {
      open: true, view: { kind: "lobby" }, onView: view => views.push(view), onPin: async () => {},
      onRename: async () => {}, onDelete: async () => {}, onUpdateProject: async () => {}, onDeleteProject: async () => {},
      rooms: [room("a", 1, "shop", "/work/shop", true), room("b", 1, "shop", "/work/shop"), room("c", null, null, null)]
    })));
    const menus = document.querySelectorAll(".nav-project-row [aria-haspopup='menu']");
    assert.deepEqual(Array.from(menus, button => button.getAttribute("aria-label")), ["More actions for project shop"]);
    const generalAdd = document.querySelectorAll(".nav-project-add");
    assert.deepEqual(Array.from(generalAdd, button => button.getAttribute("aria-label")), ["New general room"]);
    await act(() => menus[0].click());
    await act(() => Array.from(document.querySelectorAll('[role="menuitem"]'))
      .find(item => item.textContent === "New room").click());
    await act(() => generalAdd[0].click());
    assert.deepEqual(views, [{ kind: "lobby", folder: "/work/shop" }, { kind: "lobby", general: true }]);
    assert.equal(document.querySelector('[role="menu"]'), null);
  } finally {
    await act(() => root.unmount());
  }
});

test("project menu renames, changes the folder and deletes the project", async (t) => {
  const { window, document } = parseHTML("<html><body><div id='root'></div></body></html>");
  class ResizeObserver { observe() {} disconnect() {} }
  for (const [name, value] of Object.entries({ window, document, ResizeObserver, IS_REACT_ACT_ENVIRONMENT: true,
    localStorage: { getItem: () => null, setItem() {} } })) {
    const descriptor = Object.getOwnPropertyDescriptor(globalThis, name);
    Object.defineProperty(globalThis, name, { configurable: true, writable: true, value });
    t.after(() => descriptor ? Object.defineProperty(globalThis, name, descriptor) : delete globalThis[name]);
  }
  window.HTMLElement.prototype.showModal = function () {
    this.setAttribute("open", "");
    this.querySelector("input, button").dispatchEvent(new window.Event("focusin", { bubbles: true }));
  };
  window.HTMLElement.prototype.close = function () { this.removeAttribute("open"); };
  window.HTMLInputElement.prototype.select = () => {};
  const server = await createServer({ configFile: false, optimizeDeps: { noDiscovery: true },
    server: { middlewareMode: true, watch: null, ws: false } });
  t.after(() => server.close());
  const { default: Nav } = await server.ssrLoadModule("/src/components/navigator/Nav.tsx");
  const { createRoot } = await import("react-dom/client");
  const root = createRoot(document.getElementById("root"));
  const room = (code, folder_missing = false) => ({ code, name: code, project_id: 1, project: "strix",
    folder: "/tmp/strix", folder_missing, pinned: false, pending_permissions: 0 });
  const updates = [];
  const deletes = [];
  const render = rooms => root.render(createElement(Nav, {
    open: true, view: { kind: "lobby" }, onView() {}, onPin: async () => {}, onRename: async () => {},
    onDelete: async () => {}, onUpdateProject: async (...args) => updates.push(args),
    onDeleteProject: async id => deletes.push(id), rooms
  }));
  try {
    await act(() => render([room("a"), room("b")]));
    const nav = document.querySelector("nav");
    assert.equal(nav.querySelector(".nav-project-warning"), null);
    const more = nav.querySelector(".nav-project-row [aria-haspopup='menu']");
    assert.equal(more.getAttribute("aria-label"), "More actions for project strix");
    const key = (target, key) => act(async () => {
      target.dispatchEvent(Object.assign(new window.Event("keydown", { bubbles: true }), { key }));
    });
    await key(more, "ArrowDown");
    assert.deepEqual(Array.from(nav.querySelectorAll('[role="menuitem"]'), item => item.textContent),
      ["New room", "Rename", "Change folder", "Delete"]);
    await act(() => nav.querySelectorAll('[role="menuitem"]')[1].click());
    const input = nav.querySelector("dialog input");
    assert.equal(input.value, "strix");
    // linkedom reports no input type, and React only wires onChange for known text types.
    input.type = "text";
    await act(async () => {
      // React tracks the value itself, so set it through the prototype setter.
      Object.getOwnPropertyDescriptor(window.HTMLInputElement.prototype, "value").set.call(input, "New");
      input.dispatchEvent(new window.Event("input", { bubbles: true }));
    });
    await key(input, "Enter");
    assert.deepEqual(updates, [[1, { name: "New" }]]);
    await act(() => more.click());
    await act(() => nav.querySelectorAll('[role="menuitem"]')[2].click());
    assert.match(nav.querySelector("dialog").textContent, /Change project folder/);
    assert.equal(nav.querySelector("dialog input").value, "/tmp/strix");
    assert.equal(Array.from(nav.querySelectorAll("dialog button")).find(b => b.textContent === "Save").disabled, true);
    await act(async () => Array.from(nav.querySelectorAll("dialog button")).find(b => b.textContent === "Cancel").click());
    await act(() => more.click());
    await act(() => nav.querySelector(".room-delete").click());
    const dialog = nav.querySelector("dialog");
    assert.match(dialog.textContent, /Delete project\?/);
    assert.match(dialog.textContent, /2 open rooms/);
    assert.match(dialog.textContent, /\/tmp\/strix/);
    await act(async () => Array.from(dialog.querySelectorAll("button")).find(b => b.textContent === "Delete project").click());
    assert.deepEqual(deletes, [1]);
    // One room with a missing folder is enough to flag the project and open "Change folder" from the badge.
    await act(() => render([room("a"), room("b", true)]));
    const warning = nav.querySelector(".nav-project-warning");
    assert.equal(warning.getAttribute("aria-label"), "Folder of strix is missing. Change folder");
    assert.equal(warning.title, "Folder not found — change folder");
    assert.equal(nav.querySelector('[role="menu"]'), null);
    await act(() => warning.click());
    const folderDialog = nav.querySelector("dialog");
    assert.equal(folderDialog.querySelector("h2").textContent, "Change project folder");
    assert.equal(folderDialog.querySelector("input").value, "/tmp/strix");
    assert.match(folderDialog.textContent, /The folder \/tmp\/strix no longer exists\. Choose where the project moved\./);
    await act(async () => Array.from(folderDialog.querySelectorAll("button")).find(b => b.textContent === "Cancel").click());
    assert.equal(nav.querySelector("dialog"), null);
    await act(() => render([room("a"), room("b")]));
    assert.equal(nav.querySelector(".nav-project-warning"), null);
    await act(() => more.click());
    await act(() => nav.querySelectorAll('[role="menuitem"]')[2].click());
    assert.doesNotMatch(nav.querySelector("dialog").textContent, /no longer exists/);
  } finally {
    await act(() => root.unmount());
  }
});

for (const platform of ["Windows", "Macintosh"]) {
  test(`desktop header dispatches window actions and reflects native resize events on ${platform}`, async (t) => {
    const navigator = { userAgent: platform };
    const { window, document } = parseHTML("<html><body><div id='root'></div></body></html>");
    for (const [name, value] of Object.entries({ window, document, navigator, IS_REACT_ACT_ENVIRONMENT: true })) {
      const previous = Object.getOwnPropertyDescriptor(globalThis, name);
      Object.defineProperty(globalThis, name, { configurable: true, writable: true, value });
      t.after(() => previous ? Object.defineProperty(globalThis, name, previous) : delete globalThis[name]);
    }
    const server = await createServer({ configFile: false, optimizeDeps: { noDiscovery: true },
      server: { middlewareMode: true, watch: null, ws: false } });
    t.after(() => server.close());
    const { default: AppHeader } = await server.ssrLoadModule("/src/components/navigator/AppHeader.tsx");
    const { createRoot } = await import("react-dom/client");
    const root = createRoot(document.getElementById("root"));
    const actions = [];
    let maximized = false;
    mockWindows("main");
    mockIPC((command, args) => {
      if (command === "plugin:window|is_fullscreen") return maximized;
      if (command === "plugin:window|set_fullscreen") return actions.push([command, args.value]);
      if (command === "plugin:window|is_maximized") return maximized;
      actions.push(command);
    }, { shouldMockEvents: true });
    try {
      await act(() => root.render(createElement(AppHeader, { open: true, onToggle() {} })));
      const buttons = [...document.querySelectorAll(".app-header > .window-controls:last-child button")];
      if (platform === "Macintosh") {
        const label = () => buttons[1].getAttribute("aria-label");
        const resize = () => act(() => emit(TauriEvent.WINDOW_RESIZED, { width: 1440, height: 900 }));
        assert.equal(label(), "Enter Full Screen");
        await act(async () => buttons[1].click());
        maximized = true;
        await resize();
        assert.equal(label(), "Exit Full Screen");
        await act(async () => buttons[1].click());
        assert.deepEqual(actions, [["plugin:window|set_fullscreen", true], ["plugin:window|set_fullscreen", false]]);
        maximized = false;
        await resize();
        assert.equal(label(), "Enter Full Screen");
        return;
      }
      assert.deepEqual(buttons.map(b => b.getAttribute("aria-label")), ["Minimize", "Maximize", "Close"]);
      const icon = () => buttons[1].querySelector("path").getAttribute("d");
      const initial = icon();
      await act(() => buttons.forEach(button => button.click()));
      assert.deepEqual(actions, ["plugin:window|minimize", "plugin:window|toggle_maximize", "plugin:window|close"]);
      maximized = true;
      await act(() => emit(TauriEvent.WINDOW_RESIZED, { width: 1440, height: 900 }));
      assert.equal(buttons[1].getAttribute("aria-label"), "Restore");
      assert.notEqual(icon(), initial);
    } finally {
      await act(() => root.unmount());
      clearMocks();
    }
  });
}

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
  const { default: Splitter } = await server.ssrLoadModule("/src/components/shared/Splitter.tsx");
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

test("sidebar restores only a width within its limits, and survives blocked storage", async (t) => {
  const storage = new Map();
  const mount = await loadNav(t, storage);
  const width = async () => {
    const view = await mount([sidebarRoom("a", 1, "shop")]);
    const value = view.document.querySelector("nav").style.flexBasis;
    await view.unmount();
    return value;
  };
  for (const [stored, expected] of [["180", "180px"], ["420", "420px"], ["179", "272px"], ["421", "272px"], ["wide", "272px"]]) {
    storage.set("strix.sidebarWidth", stored);
    assert.equal(await width(), expected, stored);
  }

  Object.defineProperty(globalThis, "localStorage", { configurable: true, writable: true, value: {
    getItem() { throw new Error("blocked"); }, setItem() { throw new Error("blocked"); },
  } });
  const view = await mount([sidebarRoom("a", 1, "shop")]);
  try {
    assert.equal(view.document.querySelector("nav").style.flexBasis, "272px");
    await act(() => view.document.querySelector(".nav-project").click());
    assert.equal(view.document.querySelector(".nav-project").getAttribute("aria-expanded"), "false");
  } finally {
    await view.unmount();
  }
});

test("sidebar reports an unreachable Hub and a failed pin, and names folders and waiting rooms", async (t) => {
  await loadNav(t, new Map());
  const server = await createServer({ configFile: false, optimizeDeps: { noDiscovery: true },
    server: { middlewareMode: true, watch: null, ws: false } });
  t.after(() => server.close());
  const { default: Nav } = await server.ssrLoadModule("/src/components/navigator/Nav.tsx");
  const { createRoot } = await import("react-dom/client");
  const { document } = globalThis;
  const root = createRoot(document.getElementById("root"));
  const pins = [];
  const views = [];
  let fail = true;
  const props = {
    open: true, rooms: [], error: null, view: { kind: "lobby" }, onView: view => views.push(view),
    onPin: async (...args) => { pins.push(args); if (fail) throw new Error("Hub is busy"); },
    onRename: async () => {}, onDelete: async () => {}, onUpdateProject: async () => {}, onDeleteProject: async () => {},
  };
  const render = extra => act(async () => root.render(createElement(Nav, { ...props, ...extra })));
  const text = () => document.querySelector("nav").textContent;
  const current = () => Array.from(document.querySelectorAll('.nav-actions [aria-current="page"]'), b => b.title);
  try {
    await render();
    assert.match(text(), /No rooms yet\./);
    assert.deepEqual(current(), ["New room"]);
    await render({ error: "offline", view: { kind: "connections" } });
    assert.match(text(), /Hub not reachable: offline/);
    assert.doesNotMatch(text(), /No rooms yet\./);
    assert.deepEqual(current(), ["Connections"]);
    await render({ view: { kind: "skills" } });
    assert.deepEqual(current(), ["Skills"]);
    await act(() => document.querySelector('[title="New room"]').click());
    await act(() => document.querySelector('[title="Connections"]').click());
    await act(() => document.querySelector('[title="Skills"]').click());
    assert.deepEqual(views, [{ kind: "lobby" }, { kind: "connections" }, { kind: "skills" }]);

    const folderOnly = { ...sidebarRoom("f", 5, null, 2), folder: "/work/site" };
    const noProject = sidebarRoom("n", null, null);
    await render({ rooms: [noProject, folderOnly] });
    assert.deepEqual(Array.from(document.querySelectorAll(".nav-project"), b => b.title), ["/work/site", "General"]);
    assert.equal(document.querySelector(".nav-item").getAttribute("aria-label"), "f, 2 waiting for permission");
    assert.equal(document.querySelectorAll(".nav-item")[1].getAttribute("aria-label"), "n");
    assert.equal(document.querySelector(".nav-item .badge").textContent, "2");
    assert.equal(document.querySelectorAll('[aria-label^="Project actions"], .nav-project-row [aria-haspopup="menu"]').length, 1);
    await act(() => document.querySelector(".nav-item").click());
    assert.deepEqual(views.at(-1), { kind: "room", code: "f" });

    await render({ rooms: [sidebarRoom("a", 1, "shop", 0, true)] });
    const pin = () => document.querySelector(".nav-pin");
    assert.equal(pin().getAttribute("aria-label"), "Unpin a");
    await act(async () => pin().click());
    assert.deepEqual(pins, [["a", false]]);
    assert.equal(document.querySelector('[role="alert"]').textContent, "Could not pin: Error: Hub is busy");
    fail = false;
    await act(async () => pin().click());
    assert.equal(document.querySelector('[role="alert"]'), null);
  } finally {
    await act(() => root.unmount());
  }
});
