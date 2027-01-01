// Locks Room info and Canvas beside the chat: order, slides and what a narrow window keeps. Run: npm test.
import assert from "node:assert/strict";
import { test } from "node:test";
import { notifyManager, QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { parseHTML } from "linkedom";
import { act, createElement } from "react";
import { createServer } from "vite";

const WIDE = 1200;
const NARROW = 880;
/** What the default sidebar leaves in a window of 1280px, such as a 2560px screen at 200%. */
const LAPTOP = 1001;
/** Left and right edge of each pane in a workspace of 1200px. */
const EDGES = { room: [0, 420], splitter: [420, 427], "side-panel": [427, 767], canvas: [767, 1200], "pv-panel": [767, 1200] };

const firstClass = (el) => el.className.split(" ")[0];

async function renderRoom(t, startWidth, stored = new Map(), messages = []) {
  const { window, document } = parseHTML("<html><body><div id='header'></div><div id='root'></div></body></html>");
  document.oninput = null;
  const rootEl = document.getElementById("root");
  const header = document.getElementById("header");
  let width = startWidth;
  const focused = [];
  const observers = new Set();
  const slides = [];
  Object.assign(window.HTMLElement.prototype, {
    scrollIntoView() {},
    focus() { focused.push(this); },
    getBoundingClientRect() {
      const [left, right] = EDGES[firstClass(this)] ?? [0, width];
      return { left, right, top: 0, bottom: 800, width: right - left, height: 800 };
    },
    animate(frames) {
      const slide = {
        element: this, frames, cancelled: false, progress: 1,
        effect: { getComputedTiming: () => ({ progress: slide.progress }) },
        cancel() { slide.cancelled = true; },
      };
      slides.push(slide);
      return slide;
    },
  });
  Object.defineProperty(window.HTMLElement.prototype, "offsetWidth", {
    configurable: true,
    get() { return this.getBoundingClientRect().width; },
  });
  Object.defineProperty(rootEl, "clientWidth", { get: () => width });
  window.matchMedia = () => ({ matches: false });
  const globals = {
    window, document, IS_REACT_ACT_ENVIRONMENT: true,
    ResizeObserver: class {
      constructor(callback) { this.callback = callback; }
      observe(el) { if (el === rootEl) observers.add(this.callback); }
      unobserve() {}
      disconnect() { observers.delete(this.callback); }
    },
    getComputedStyle: (el) => ({
      minWidth: { "side-panel": "340px", canvas: "360px" }[firstClass(el)] ?? "0px",
      getPropertyValue: () => "",
    }),
    DOMParser: class { parseFromString() { return { querySelector: () => null }; } },
    localStorage: {
      getItem: (key) => stored.get(key) ?? null,
      setItem: (key, value) => stored.set(key, value),
      removeItem: (key) => stored.delete(key),
    },
  };
  // Hooks run in order, and the unmount needs the globals below.
  let unmount = async () => {};
  t.after(() => unmount());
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
    invoke(_command, { path }) {
      if (path === "/rooms/demo") {
        return Promise.resolve({ room: { name: "Demo", folder: "project", permission_mode: "auto" }, members: [] });
      }
      if (path === "/rooms/demo/canvas") {
        return Promise.resolve({ version: 1, pages: [{ name: "Home", boards: [{ file: "index.html", width: 100, height: 100 }] }] });
      }
      if (path.startsWith("/rooms/demo/messages?")) return Promise.resolve(messages);
      if (path.endsWith("/env")) return Promise.resolve(null);
      return Promise.resolve([]);
    },
  };
  const server = await createServer({
    configFile: false,
    optimizeDeps: { noDiscovery: true },
    server: { middlewareMode: true, watch: null, ws: false },
    // Mermaid measures text in a real browser. A fixed drawing is enough for the panel.
    ssr: { noExternal: ["mermaid"] },
    plugins: [{
      name: "mermaid-stub",
      enforce: "pre",
      resolveId: (id) => (id === "mermaid" ? "\0mermaid-stub" : null),
      load: (id) => (id === "\0mermaid-stub"
        ? `export default { initialize() {}, render: async () => ({ svg: '<svg viewBox="0 0 200 100"></svg>' }) };`
        : null),
    }],
  });
  t.after(() => server.close());
  const { default: Room } = await server.ssrLoadModule("/src/components/workspace/Room.tsx");
  const { createRoot } = await import("react-dom/client");
  const client = new QueryClient();
  const root = createRoot(rootEl);
  notifyManager.setScheduler(queueMicrotask);
  t.after(() => notifyManager.setScheduler((callback) => setTimeout(callback, 0)));
  unmount = async () => {
    await act(async () => root.unmount());
    client.clear();
  };
  await act(async () => root.render(createElement(QueryClientProvider, { client },
    createElement(Room, { code: "demo", header }),
  )));

  const find = (label) => document.querySelector(`[aria-label="${label}"]`);
  return {
    find, slides,
    chat: rootEl.querySelector(".room"),
    panel: () => rootEl.querySelector(".side-panel"),
    canvas: () => rootEl.querySelector(".canvas"),
    panes: () => Array.from(rootEl.children, (el) => (el.hidden ? `${firstClass(el)} (hidden)` : firstClass(el))),
    lastFocused: () => focused.at(-1),
    click: (label) => act(async () => find(label).click()),
    moves: (from) => slides.slice(from).map(({ element, frames }) => [firstClass(element), ...frames.map((f) => f.transform)]),
    resize: (next) => act(async () => { width = next; observers.forEach((callback) => callback()); }),
  };
}

test("Room info opens between the chat and Canvas, and each panel slides on its own", async (t) => {
  const room = await renderRoom(t, WIDE);
  await room.click("Open canvas");
  assert.deepEqual(room.panes(), ["room", "splitter", "canvas"]);

  // Canvas uncovers Room info and keeps its width meanwhile.
  let start = room.slides.length;
  await room.click("Open room info");
  assert.deepEqual(room.panes(), ["room", "splitter", "side-panel", "splitter", "canvas"]);
  assert.deepEqual(room.moves(start), ["canvas", "splitter"].map((pane) => [pane, "translateX(-340px)", "translateX(0)"]));
  assert.equal(room.canvas().style.marginRight, "-340px");
  assert.equal(room.canvas().style.flex, "0 0 773px", "the chat has its final width from the first frame");
  await act(async () => room.slides[start].onfinish());
  assert.ok(!room.canvas().style.marginRight && !room.canvas().style.flex);

  // Closing Canvas moves Room info to the right edge, then unmounts Canvas.
  start = room.slides.length;
  await room.click("Close canvas");
  assert.deepEqual(room.moves(start), ["splitter", "side-panel", "splitter", "canvas"]
    .map((pane) => [pane, "translateX(0)", "translateX(433px)"]));
  await act(async () => room.slides[start].onfinish());
  assert.deepEqual(room.panes(), ["room", "side-panel"]);
  assert.ok(!room.chat.classList.contains("split"));

  // Opening Canvas again half way through a close resumes from where it was.
  await room.click("Open canvas");
  await room.click("Close canvas");
  room.slides.at(-4).progress = 0.5;
  start = room.slides.length;
  await room.click("Open canvas");
  assert.deepEqual(room.moves(start)[0], ["splitter", "translateX(216.5px)", "translateX(0)"]);
  assert.deepEqual(room.panes(), ["room", "splitter", "side-panel", "splitter", "canvas"]);

  // Closing from the panel itself returns focus to its header button.
  start = room.slides.length;
  await act(async () => room.panel().querySelector('[aria-label="Close room info"]').click());
  assert.ok(room.lastFocused() === room.find("Open room info"));
  await act(async () => room.slides[start].onfinish());
  assert.deepEqual(room.panes(), ["room", "splitter", "canvas"]);
  assert.ok(!room.canvas().style.marginRight);
});

test("both panels fit a 1280px window", async (t) => {
  const room = await renderRoom(t, LAPTOP);
  await room.click("Open room info");
  await room.click("Open canvas");
  assert.deepEqual(room.panes(), ["room", "splitter", "side-panel", "splitter", "canvas"]);
});

test("the edge of Canvas resizes it against the chat while Room info keeps its width", async (t) => {
  const room = await renderRoom(t, WIDE);
  await room.click("Open canvas");
  assert.equal(room.find("Resize canvas"), null, "the divider of the chat is already the edge of Canvas");
  await room.click("Open room info");
  assert.ok(room.find("Resize chat"));
  await act(async () => room.find("Resize canvas")
    .dispatchEvent(Object.assign(new window.Event("keydown", { bubbles: true, cancelable: true }), { key: "ArrowLeft" })));
  assert.equal(room.chat.style.flexBasis, "404px");
});

test("an expanded Canvas hides Room info until its button is used again", async (t) => {
  const room = await renderRoom(t, WIDE);
  await room.click("Open room info");
  await room.click("Open canvas");
  const slides = room.slides.length;
  await room.click("Expand canvas");
  assert.deepEqual(room.panes(), ["room", "canvas"]);
  assert.equal(room.chat.style.display, "none");
  assert.equal(room.slides.length, slides, "expanding does not slide");
  await room.click("Open room info");
  assert.deepEqual(room.panes(), ["room", "splitter", "side-panel", "splitter", "canvas"]);
  assert.notEqual(room.chat.style.display, "none");
});

test("a narrow window shows the last opened panel and keeps Canvas mounted behind Room info", async (t) => {
  const room = await renderRoom(t, NARROW);
  await room.click("Open canvas");
  const canvas = room.canvas();
  await room.click("Open room info");
  assert.deepEqual(room.panes(), ["room", "side-panel", "canvas (hidden)"]);
  assert.ok(room.canvas() === canvas, "the same Canvas keeps its page, zoom and draft");
  assert.ok(room.chat.classList.contains("split"));

  const slides = room.slides.length;
  await room.resize(WIDE);
  assert.deepEqual(room.panes(), ["room", "splitter", "side-panel", "splitter", "canvas"]);
  assert.ok(room.canvas() === canvas);
  await room.resize(NARROW);
  assert.equal(room.slides.length, slides, "resizing does not slide");

  await room.click("Close room info");
  await act(async () => room.slides[slides].onfinish());
  assert.deepEqual(room.panes(), ["room"], "closing gives the chat the whole window");
});

test("the open panels are saved for the room and come back without sliding", async (t) => {
  const stored = new Map();
  await t.test("opening them", async (first) => {
    const room = await renderRoom(first, WIDE, stored);
    await room.click("Open canvas");
    await room.click("Open room info");
    assert.equal(stored.get("strix.sidePanels.demo"), '["canvas","info"]');
  });
  await t.test("opening the room again", async (second) => {
    const room = await renderRoom(second, WIDE, stored);
    assert.deepEqual(room.panes(), ["room", "splitter", "side-panel", "splitter", "canvas"]);
    assert.equal(room.slides.length, 0);

    await room.click("Close canvas");
    assert.equal(stored.get("strix.sidePanels.demo"), '["info"]');
    await act(async () => room.slides[0].onfinish());
    await room.click("Close room info");
    assert.equal(stored.has("strix.sidePanels.demo"), false);
  });
});

test("a stored value that names no panel is ignored", async (t) => {
  const room = await renderRoom(t, WIDE, new Map([["strix.sidePanels.demo", '{"canvasFull":true}']]));
  assert.deepEqual(room.panes(), ["room"]);
});

test("attachment preview keeps chat usable and restores the same Canvas without saving preview", async (t) => {
  const stored = new Map();
  const file = { id: 42, path: "notes.txt", name: "notes.txt", mime: "text/plain", bytes: 10 };
  const room = await renderRoom(t, WIDE, stored, [
    { id: 1, kind: "chat", from: "You", body: "Notes", created_at: 1, attachments: [file] },
  ]);
  const input = room.chat.querySelector(".composer textarea");
  const card = room.chat.querySelector(".card-file");
  await room.click("Open canvas");
  const canvas = room.canvas();
  const start = room.slides.length;
  await act(async () => card.click());
  assert.deepEqual(room.panes(), ["room", "splitter", "pv-panel", "canvas (hidden)"]);
  assert.equal(room.chat.parentElement.querySelector(".scrim"), null);
  assert.equal(card.getAttribute("aria-pressed"), "true");
  assert.equal(room.chat.querySelector(".composer textarea"), input);
  assert.ok(input && !input.disabled);
  assert.equal(stored.get("strix.sidePanels.demo"), '["canvas"]');
  await room.click("Close preview");
  assert.deepEqual(room.panes(), ["room", "splitter", "canvas"]);
  assert.equal(room.canvas(), canvas);
  assert.equal(room.slides.length, start);
  assert.equal(card.getAttribute("aria-pressed"), "false");
});

const reply = [
  "| File | Note |",
  "|---|---|",
  "| [notes.md](/work/notes.md) | plan |",
  "",
  "```mermaid",
  "flowchart LR",
  "  A --> B",
  "```",
].join("\n");

test("Expand opens a table or diagram in the preview panel, and a chip in a cell opens there too", async (t) => {
  const room = await renderRoom(t, WIDE, new Map(), [{ id: 1, kind: "chat", from: "Codex", body: reply, created_at: 1 }]);
  const root = room.chat.parentElement;
  const expands = () => Array.from(room.chat.querySelectorAll("button")).filter((b) => b.textContent === "Expand");
  const panel = () => root.querySelector(".pv-panel");
  const actions = () => Array.from(panel().querySelectorAll(".pv-tools button"), (b) => b.getAttribute("aria-label") ?? b.textContent);
  // The diagram is drawn after Mermaid loads.
  for (let i = 0; i < 100 && expands().length < 2; i++) await act(() => new Promise((done) => setTimeout(done, 10)));
  const [table, graph] = expands();
  assert.equal(table.getAttribute("aria-haspopup"), null);

  // linkedom tracks no focus, so the last focused element stands in for it.
  Object.defineProperty(root.ownerDocument, "activeElement", { configurable: true, get: () => room.lastFocused() ?? null });
  await act(async () => table.click());
  assert.equal(root.querySelector("dialog"), null);
  assert.equal(panel().querySelector("h2").textContent, "Table · 2 columns × 1 row");
  assert.deepEqual(actions(), ["Copy"]);
  assert.equal(table.getAttribute("aria-pressed"), "true");

  assert.ok(room.lastFocused() === panel(), "the opened panel takes focus");

  const tablePanel = panel();
  const chip = tablePanel.querySelector("td button.file-chip");
  chip.focus();
  await act(async () => chip.click());
  assert.equal(panel().querySelector("h2").textContent, "notes.md");
  assert.ok(panel() !== tablePanel && room.lastFocused() === panel(), "the new panel keeps the focus");
  assert.equal(table.getAttribute("aria-pressed"), "false");
  await room.click("Close preview");
  assert.ok(room.lastFocused() === table, "focus returns to what first opened the panel");

  await act(async () => graph.click());
  assert.equal(root.querySelector("dialog"), null);
  assert.equal(panel().querySelector("h2").textContent, "Graph · Mermaid");
  assert.deepEqual(actions(), ["Zoom out", "Zoom in", "Fit", "100%", "Copy"]);
  assert.equal(panel().querySelector(".pv-zoom").textContent, "100%");
  assert.equal(graph.getAttribute("aria-pressed"), "true");
  await room.click("Zoom in");
  assert.equal(panel().querySelector(".pv-zoom").textContent, "125%");
});

const notes = { id: 42, path: "notes.txt", name: "notes.txt", mime: "text/plain", bytes: 10 };

const pressEscape = (el, window) => act(async () => el.dispatchEvent(
  Object.assign(new window.Event("keydown", { bubbles: true, cancelable: true }), { key: "Escape" })));

test("the preview takes focus when the user opens it, and Escape returns it to the opening control", async (t) => {
  const room = await renderRoom(t, WIDE, new Map(), [
    { id: 1, kind: "chat", from: "You", body: "Notes", created_at: 1, attachments: [notes] },
  ]);
  const { ownerDocument } = room.chat;
  const window = ownerDocument.defaultView;
  const card = room.chat.querySelector(".card-file");
  const panel = () => room.chat.parentElement.querySelector(".pv-panel");
  // linkedom tracks no focus, so the last focused element stands in for it.
  Object.defineProperty(ownerDocument, "activeElement", { configurable: true, get: () => room.lastFocused() ?? null });

  await act(async () => card.click());
  assert.ok(room.lastFocused() === panel());
  assert.equal(panel().getAttribute("tabindex"), "-1");

  const first = panel();
  await act(async () => card.click());
  assert.ok(panel() !== first && room.lastFocused() === panel(), "opening the same file again focuses the new panel");

  const start = room.slides.length;
  await pressEscape(panel(), window);
  assert.ok(room.lastFocused() === card);
  await act(async () => room.slides[start].onfinish());
  assert.equal(panel(), null);
});

test("a preview that comes back from behind Canvas does not take focus", async (t) => {
  const room = await renderRoom(t, WIDE, new Map(), [
    { id: 1, kind: "chat", from: "You", body: "Notes", created_at: 1, attachments: [notes] },
  ]);
  const card = room.chat.querySelector(".card-file");
  await act(async () => card.click());
  await room.click("Open canvas");
  card.focus();
  await room.click("Close canvas");
  assert.deepEqual(room.panes(), ["room", "splitter", "pv-panel"]);
  assert.ok(room.lastFocused() === card);
});

test("closing the preview focuses the message box when the button that opened it is gone", async (t) => {
  const room = await renderRoom(t, WIDE, new Map(), [
    { id: 1, kind: "chat", from: "You", body: "Notes", created_at: 1, attachments: [notes] },
  ]);
  const { ownerDocument } = room.chat;
  const input = room.chat.querySelector("#msg");
  const card = room.chat.querySelector(".card-file");
  // linkedom tracks no focus, so the test says what has it.
  let active = () => room.lastFocused() ?? null;
  Object.defineProperty(ownerDocument, "activeElement", { configurable: true, get: () => active() });

  // WebKit leaves the body focused when nothing was.
  active = () => ownerDocument.body;
  await act(async () => card.click());
  let start = room.slides.length;
  await room.click("Close preview");
  assert.ok(room.lastFocused() === input, "the body is no place to return to");
  await act(async () => room.slides[start].onfinish());

  active = () => room.lastFocused() ?? null;
  await act(async () => card.click());
  card.remove();
  start = room.slides.length;
  await room.click("Close preview");
  assert.ok(room.lastFocused() === input, "a virtualized row took the button with it");
});

test("closing a preview that hides Canvas in a narrow window forgets the artboard to show", async (t) => {
  const room = await renderRoom(t, NARROW, new Map(), [
    { id: 1, kind: "chat", from: "Codex", body: "See .strix/canvas/Home/missing.html", created_at: 1, attachments: [notes] },
  ]);
  // Canvas reports a missing artboard each time it is asked to show it.
  const report = () => room.canvas().querySelector(".canvas-flash")?.textContent;
  const settle = () => act(() => new Promise((done) => setTimeout(done, 50)));
  await act(async () => room.chat.querySelector("button.file-chip").click());
  await settle();
  assert.equal(report(), "Home/missing.html is not in the canvas");

  await act(async () => room.chat.querySelector(".card-file").click());
  assert.deepEqual(room.panes(), ["room", "splitter", "pv-panel", "canvas (hidden)"]);
  const start = room.slides.length;
  await room.click("Close preview");
  await act(async () => room.slides[start].onfinish());
  assert.deepEqual(room.panes(), ["room"]);

  await room.click("Open canvas");
  await settle();
  assert.equal(report(), undefined);
});

test("Room info slides alone when Canvas is closed, and swapping the preview with Canvas does not slide", async (t) => {
  const room = await renderRoom(t, WIDE, new Map(), [
    { id: 1, kind: "chat", from: "You", body: "Notes", created_at: 1, attachments: [notes] },
  ]);
  await room.click("Open room info");
  assert.deepEqual(room.moves(0), [["side-panel", "translateX(340px)", "translateX(0)"]]);
  assert.equal(room.panel().style.marginRight ?? "", "");
  await room.click("Close room info");
  assert.deepEqual(room.moves(1), [["side-panel", "translateX(0)", "translateX(340px)"]]);
  await act(async () => room.slides[1].onfinish());
  assert.deepEqual(room.panes(), ["room"]);

  await room.click("Open canvas");
  let start = room.slides.length;
  await act(async () => room.chat.querySelector(".card-file").click());
  assert.deepEqual(room.panes(), ["room", "splitter", "pv-panel", "canvas (hidden)"]);
  await room.click("Open canvas");
  assert.equal(room.slides.length, start, "neither swap slides");
  assert.deepEqual(room.panes(), ["room", "splitter", "canvas"]);

  await act(async () => room.chat.querySelector(".card-file").click());
  await room.click("Close preview");
  assert.equal(room.slides.length, start, "closing back to Canvas does not slide either");

  await room.click("Close canvas");
  await act(async () => room.slides[start].onfinish());
  start = room.slides.length;
  await act(async () => room.chat.querySelector(".card-file").click());
  assert.deepEqual(room.moves(start), ["splitter", "pv-panel"]
    .map((pane) => [pane, "translateX(780px)", "translateX(0)"]));
});

test("without motion or animation support a panel opens and closes at once", async (t) => {
  const room = await renderRoom(t, WIDE);
  const window = room.chat.ownerDocument.defaultView;
  window.matchMedia = () => ({ matches: true });
  await room.click("Open canvas");
  await room.click("Close canvas");
  assert.equal(room.slides.length, 0);
  assert.deepEqual(room.panes(), ["room"]);

  window.matchMedia = () => ({ matches: false });
  window.HTMLElement.prototype.animate = undefined;
  await room.click("Open canvas");
  await room.click("Close canvas");
  assert.deepEqual(room.panes(), ["room"]);
});
