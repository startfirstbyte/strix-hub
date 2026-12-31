// The room re-renders while agents work, and the viewer must not redo its file each time. Run: npm test.
import assert from "node:assert/strict";
import { after, before, test } from "node:test";
import { parseHTML } from "linkedom";
import { marked } from "marked";
import { act, createElement } from "react";
import { createServer } from "vite";

const { window, document } = parseHTML("<html><body><div id='root'></div></body></html>");
window.HTMLElement.prototype.scrollIntoView = () => {};
const globals = { window, document, IS_REACT_ACT_ENVIRONMENT: true };
const previous = new Map();
let server, FileViewer, hub, createRoot;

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
  ({ default: FileViewer } = await server.ssrLoadModule("/src/components/inspector/FileViewer.tsx"));
  ({ hub } = await server.ssrLoadModule("/src/lib/api.ts"));
  ({ createRoot } = await import("react-dom/client"));
});

after(async () => {
  await server?.close();
  for (const [name, descriptor] of previous) {
    if (descriptor) Object.defineProperty(globalThis, name, descriptor);
    else delete globalThis[name];
  }
});

async function view(t, local, text) {
  t.mock.method(hub, "localFile", async () => ({ path: local.path, mime: "text/plain", text, data_url: null, truncated: false }));
  const root = createRoot(document.getElementById("root"));
  t.after(() => act(async () => root.unmount()));
  // A new `onClose` each time, as the room passes.
  const render = () => act(async () => root.render(createElement(FileViewer, { local, onClose() {} })));
  await render();
  return render;
}

test("a markdown preview is parsed once, however often the room renders", async (t) => {
  const parse = t.mock.method(marked, "parse");
  const render = await view(t, { name: "notes.md", path: "/work/notes.md", lines: null }, "# Plan");

  await render();
  await render();

  assert.equal(parse.mock.callCount(), 1);
  assert.match(document.querySelector("iframe").getAttribute("srcDoc"), /<h1>Plan<\/h1>/);
});

test("the numbered lines of a file are split once and keep the named lines lit", async (t) => {
  const text = "one\ntwo\nthree";
  const split = t.mock.method(String.prototype, "split");
  const splits = () => split.mock.calls.filter((call) => String(call.this) === text).length;
  const render = await view(t, { name: "a.txt", path: "/work/a.txt", lines: "2–3" }, text);

  await render();
  await render();

  assert.equal(splits(), 1);
  assert.deepEqual([...document.querySelectorAll(".pv-line.hit")].map((line) => line.textContent), ["2two", "3three"]);
});

test("a late read cannot replace the new file and reopening it reloads", async (t) => {
  const slow = Promise.withResolvers();
  const read = t.mock.method(hub, "localFile", (path) =>
    path === "/slow" ? slow.promise : Promise.resolve({ text: "latest", data_url: null }));
  const root = createRoot(document.getElementById("root"));
  t.after(() => act(async () => root.unmount()));
  const open = (name, key) => act(async () => root.render(createElement(FileViewer, {
    key, local: { name, path: "/" + name }, onClose() {},
  })));
  await open("slow", 1);
  await open("fast", 2);
  await act(async () => slow.resolve({ text: "old", data_url: null }));
  assert.equal(document.querySelector(".pv-text").textContent, "latest");
  await act(async () => document.querySelector(".pv-actions button").click());
  assert.ok(document.querySelector(".pv-code.is-wrap"));
  await open("fast", 3);
  assert.equal(read.mock.callCount(), 3);
  assert.equal(document.querySelector(".pv-code.is-wrap"), null);
});

test("images start fitted and support step zoom, natural size and refitting", async (t) => {
  t.mock.method(hub, "localFile", async () => ({ mime: "image/png", data_url: "data:image/png;base64,AA==" }));
  const root = createRoot(document.getElementById("root"));
  t.after(() => act(async () => root.unmount()));
  await act(async () => root.render(createElement(FileViewer, {
    local: { name: "picture.png", path: "/picture.png" }, onClose() {},
  })));
  const button = (text) => [...document.querySelectorAll(".pv-actions button")]
    .find((el) => el.textContent === text || el.getAttribute("aria-label") === text);
  const click = (text) => act(async () => button(text).click());
  const fit = button("Fit");
  const natural = button("100%");
  assert.equal(fit.getAttribute("aria-pressed"), "true");
  assert.equal(natural.getAttribute("aria-pressed"), "false");
  await click("Zoom in");
  assert.equal(document.querySelector(".pv-zoom").textContent, "125%");
  assert.equal(fit.getAttribute("aria-pressed"), "false");
  assert.equal(natural.getAttribute("aria-pressed"), "false");
  await click("100%");
  assert.equal(document.querySelector(".pv-zoom").textContent, "100%");
  assert.equal(fit.getAttribute("aria-pressed"), "false");
  assert.equal(natural.getAttribute("aria-pressed"), "true");
  await click("Fit");
  assert.equal(fit.getAttribute("aria-pressed"), "true");
  assert.equal(natural.getAttribute("aria-pressed"), "false");
});

test("a hidden image stage does not collapse fit zoom to zero", async (t) => {
  const callbacks = [];
  const previousObserver = Object.getOwnPropertyDescriptor(globalThis, "ResizeObserver");
  Object.defineProperty(globalThis, "ResizeObserver", {
    configurable: true,
    writable: true,
    value: class {
      constructor(callback) { callbacks.push(callback); }
      observe() {}
      disconnect() {}
    },
  });
  t.after(() => {
    if (previousObserver) Object.defineProperty(globalThis, "ResizeObserver", previousObserver);
    else delete globalThis.ResizeObserver;
  });
  t.mock.method(hub, "localFile", async () => ({ mime: "image/png", data_url: "data:image/png;base64,AA==" }));
  const root = createRoot(document.getElementById("root"));
  t.after(() => act(async () => root.unmount()));
  await act(async () => root.render(createElement(FileViewer, {
    local: { name: "wide.png", path: "/wide.png" }, onClose() {},
  })));
  const stage = document.querySelector(".pv-stage");
  const img = document.querySelector(".pv-stage img");
  let stageWidth = 400;
  let stageHeight = 400;
  Object.defineProperty(stage, "clientWidth", { configurable: true, get: () => stageWidth });
  Object.defineProperty(stage, "clientHeight", { configurable: true, get: () => stageHeight });
  Object.defineProperty(img, "naturalWidth", { configurable: true, value: 800 });
  Object.defineProperty(img, "naturalHeight", { configurable: true, value: 400 });
  await act(async () => img.dispatchEvent(new window.Event("load")));
  assert.equal(callbacks.length, 1);
  await act(async () => callbacks[0]());
  assert.equal(document.querySelector(".pv-zoom").textContent, "50%");

  stageWidth = 0;
  stageHeight = 0;
  await act(async () => callbacks[0]());
  assert.equal(document.querySelector(".pv-zoom").textContent, "50%");
});
