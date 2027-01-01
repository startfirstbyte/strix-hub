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

const footer = () => document.querySelector(".pv-foot:last-child").textContent;
const manyLines = (count) => "x\n".repeat(count);

for (const [title, text, expected] of [
  ["a final newline adds no line", "one\ntwo\n", ["1one", "2two"]],
  ["a final CRLF adds no line", "one\r\ntwo\r\n", ["1one", "2two"]],
  ["only one final newline is ignored", "one\n\n", ["1one", "2"]],
  ["an empty file has one line", "", ["1"]],
]) {
  test(title, async (t) => {
    await view(t, { name: "a.txt", path: "/work/a.txt", lines: null }, text);
    assert.deepEqual([...document.querySelectorAll(".pv-line")].map((line) => line.textContent.trimEnd()), expected);
    assert.equal(footer(), `${expected.length} ${expected.length === 1 ? "line" : "lines"} · UTF-8`);
  });
}

test("a file with replaced characters does not claim to be UTF-8", async (t) => {
  await view(t, { name: "a.txt", path: "/work/a.txt", lines: null }, "caf\uFFFD");
  assert.equal(footer(), "1 line · Some characters could not be read as UTF-8");
});

test("a file of 20,000 lines keeps its line numbers", async (t) => {
  await view(t, { name: "big.txt", path: "/work/big.txt", lines: null }, manyLines(20_000));
  assert.equal(document.querySelectorAll(".pv-line").length, 20_000);
  assert.equal(document.querySelector(".pv-code pre"), null);
  assert.doesNotMatch(footer(), /Line numbers are off/);
});

test("a longer file is one block of text without line numbers, and still wraps", async (t) => {
  const text = manyLines(20_001);
  await view(t, { name: "big.txt", path: "/work/big.txt", lines: null }, text);
  const code = document.querySelector(".pv-code");
  assert.equal(document.querySelector(".pv-line"), null);
  assert.equal(code.children.length, 1);
  assert.equal(code.querySelector("pre").textContent, text);
  assert.equal(code.getAttribute("tabindex"), "0");
  assert.match(footer(), /Line numbers are off above 20,000 lines.*20001 lines · UTF-8/);
  await act(async () => document.querySelector(".pv-actions button").click());
  assert.ok(document.querySelector(".pv-code.is-wrap pre"));
});

test("a longer file with a named range keeps its numbered lines", async (t) => {
  await view(t, { name: "big.txt", path: "/work/big.txt", lines: "3" }, manyLines(20_001));
  assert.equal(document.querySelectorAll(".pv-line").length, 20_001);
  assert.equal(document.querySelector(".pv-line.hit .pv-no").textContent, "3");
  assert.equal(document.querySelector(".pv-code pre"), null);
  assert.doesNotMatch(footer(), /Line numbers are off/);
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

test("an image larger than the stage pans by dragging and zooms with Ctrl + wheel", async (t) => {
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
  Object.defineProperty(stage, "clientWidth", { configurable: true, value: 400 });
  Object.defineProperty(stage, "clientHeight", { configurable: true, value: 400 });
  Object.defineProperty(img, "naturalWidth", { configurable: true, value: 800 });
  Object.defineProperty(img, "naturalHeight", { configurable: true, value: 800 });
  stage.getBoundingClientRect = () => ({ left: 0, top: 0, width: 400, height: 400 });
  stage.focus = () => {};
  stage.scrollLeft = 0;
  stage.scrollTop = 0;
  await act(async () => img.dispatchEvent(new window.Event("load")));
  await act(async () => callbacks[0]());
  const pointer = async (type, x, y) => {
    const event = new window.Event(type, { bubbles: true, cancelable: true });
    Object.assign(event, { clientX: x, clientY: y, button: 0, pointerId: 1, pointerType: "mouse" });
    await act(async () => stage.dispatchEvent(event));
  };

  // Fitted, there is nothing to move.
  assert.equal(stage.classList.contains("is-pannable"), false);
  await pointer("pointerdown", 200, 200);
  assert.equal(stage.classList.contains("is-panning"), false);

  const natural = [...document.querySelectorAll("button")].find((el) => el.textContent === "100%");
  await act(async () => natural.click());
  assert.equal(stage.classList.contains("is-pannable"), true);
  await pointer("pointerdown", 200, 200);
  assert.equal(stage.classList.contains("is-panning"), true);
  await pointer("pointermove", 150, 170);
  assert.equal(stage.scrollLeft, 50);
  assert.equal(stage.scrollTop, 30);
  await pointer("pointerup", 150, 170);
  assert.equal(stage.classList.contains("is-panning"), false);
  await pointer("pointermove", 0, 0);
  assert.equal(stage.scrollLeft, 50);

  const wheel = new window.Event("wheel", { bubbles: true, cancelable: true });
  Object.assign(wheel, { ctrlKey: true, deltaY: -100, deltaMode: 0, clientX: 200, clientY: 200 });
  await act(async () => stage.dispatchEvent(wheel));
  assert.equal(wheel.defaultPrevented, true);
  assert.equal(document.querySelector(".pv-zoom").textContent, "122%");
});

const attachment = { id: 7, message_id: null, from: null, path: ".strix/files/data.bin", name: "data.bin", mime: "application/octet-stream" };

function stubReveal(t, invoke = async () => {}) {
  const previousInternals = Object.getOwnPropertyDescriptor(window, "__TAURI_INTERNALS__");
  const calls = [];
  window.__TAURI_INTERNALS__ = {
    invoke: (command, args) => {
      calls.push([command, args]);
      return invoke();
    },
  };
  t.after(() => {
    if (previousInternals) Object.defineProperty(window, "__TAURI_INTERNALS__", previousInternals);
    else delete window.__TAURI_INTERNALS__;
  });
  return calls;
}

async function viewAttachment(t, folder) {
  t.mock.method(hub, "file", async () => ({ mime: attachment.mime, text: null, data_url: null }));
  const root = createRoot(document.getElementById("root"));
  t.after(() => act(async () => root.unmount()));
  await act(async () => root.render(createElement(FileViewer, { file: attachment, folder, onClose() {} })));
}

const folderButtons = () => [...document.querySelectorAll("button")].filter((el) => el.textContent === "Open in folder");
const revealed = (path) => ["plugin:opener|reveal_item_in_dir", { paths: [path] }];

test("an unsupported attachment can be shown in its folder from the toolbar and the body", async (t) => {
  const calls = stubReveal(t);
  await viewAttachment(t, "/work/room/");
  assert.match(document.querySelector(".pv-body").textContent, /This file type can't be previewed\./);
  assert.equal(folderButtons().length, 2);
  assert.ok(document.querySelector(".pv-actions button"));
  assert.ok(document.querySelector(".pv-body button"));
  for (const button of folderButtons()) await act(async () => button.click());
  const expected = revealed("/work/room/.strix/files/data.bin");
  assert.deepEqual(calls, [expected, expected]);
});

test("a Windows folder gives the attachment a backslash path", async (t) => {
  const calls = stubReveal(t);
  await viewAttachment(t, "C:\\work\\room\\");
  await act(async () => folderButtons()[0].click());
  assert.deepEqual(calls, [revealed("C:\\work\\room\\.strix\\files\\data.bin")]);
});

test("an attachment without a room folder has no folder button", async (t) => {
  await viewAttachment(t, null);
  assert.match(document.querySelector(".pv-body").textContent, /can't be previewed/);
  assert.equal(folderButtons().length, 0);
});

test("a local file that cannot be read can still be shown in its folder", async (t) => {
  const calls = stubReveal(t);
  t.mock.method(hub, "localFile", async () => { throw "Binary files can't be previewed"; });
  const root = createRoot(document.getElementById("root"));
  t.after(() => act(async () => root.unmount()));
  await act(async () => root.render(createElement(FileViewer, {
    local: { name: "app.bin", path: "/work/app.bin" }, onClose() {},
  })));
  assert.equal(document.querySelector(".pv-body .err").textContent, "Binary files can't be previewed");
  assert.equal(folderButtons().length, 2);
  await act(async () => document.querySelector(".pv-body button").click());
  assert.deepEqual(calls, [revealed("/work/app.bin")]);
});

test("a folder that cannot be opened is reported on the button", async (t) => {
  stubReveal(t, async () => { throw "No such file"; });
  const warn = t.mock.method(console, "warn", () => {});
  await viewAttachment(t, "/work/room");
  const button = document.querySelector(".pv-body button");
  await act(async () => button.click());
  assert.equal(button.textContent, "Can't open folder");
  assert.equal(button.getAttribute("title"), "No such file");
  assert.equal(warn.mock.callCount(), 1);
});
