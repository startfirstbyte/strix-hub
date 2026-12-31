import assert from "node:assert/strict";
import { after, before, test } from "node:test";
import { parseHTML } from "linkedom";
import { act, createElement } from "react";
import { createServer } from "vite";

const { window, document } = parseHTML("<html><body><div id='root'></div></body></html>");
const globals = { window, document, IS_REACT_ACT_ENVIRONMENT: true };
const previous = new Map();
let server, MessageAttachments, MessageImages, UserMessage, splitAttachments, OpenCanvasContext, OpenPreviewContext, hub, createRoot;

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
  ({ default: MessageAttachments, splitAttachments } = await server.ssrLoadModule("/src/components/workspace/chat/MessageAttachments.tsx"));
  ({ default: MessageImages } = await server.ssrLoadModule("/src/components/workspace/chat/MessageImages.tsx"));
  ({ default: UserMessage } = await server.ssrLoadModule("/src/components/workspace/UserMessage.tsx"));
  ({ OpenPreviewContext } = await server.ssrLoadModule("/src/components/workspace/preview/previewItem.ts"));
  ({ OpenCanvasContext } = await server.ssrLoadModule("/src/components/workspace/markdown/CanvasLink.tsx"));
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

const image = (overrides) => ({
  id: 7, message_id: 1, from: "You", path: "shots/a.png", name: "a.png", mime: "image/png",
  bytes: 10, note: null, created_at: 100, sha256: "aaa", ...overrides,
});
const src = () => document.querySelector("img")?.getAttribute("src");

test("an image reusing a deleted attachment ID is fetched again, a repeated one is not", async (t) => {
  let reads = 0;
  let onDisk = "aaa";
  t.mock.method(hub, "file", async () => ({ data_url: `data:image/png;base64,read${++reads}`, sha256: onDisk }));
  const root = createRoot(document.getElementById("root"));
  t.after(() => act(async () => root.unmount()));
  const show = (items) => act(async () => root.render(createElement(MessageImages, { images: items, onOpen() {} })));

  await show([image()]);
  assert.equal(src(), "data:image/png;base64,read1");

  await show([]);
  await show([image()]);
  assert.equal(src(), "data:image/png;base64,read1");
  assert.equal(reads, 1);

  // Replaced while mounted, as when the same ID arrives with another file.
  // Only the content differs: the timestamp, size and path can all repeat within one second.
  onDisk = "bbb";
  await show([image({ sha256: "bbb" })]);
  assert.equal(src(), "data:image/png;base64,read2");
  assert.equal(reads, 2);
});

test("images from an older Hub without content hashes do not share one cache entry", async (t) => {
  let reads = 0;
  t.mock.method(hub, "file", async () => ({ data_url: `data:image/png;base64,old${++reads}` }));
  const root = createRoot(document.getElementById("root"));
  t.after(() => act(async () => root.unmount()));
  const items = [image({ id: 8, sha256: undefined }), image({ id: 9, sha256: undefined, path: "shots/c.png" })];

  await act(async () => root.render(createElement(MessageImages, { images: items, onOpen() {} })));
  const shown = Array.from(document.querySelectorAll("img"), (img) => img.getAttribute("src"));
  assert.equal(new Set(shown).size, 2);
});

test("an overwritten file is shown but never cached under the attached hash", async (t) => {
  let reads = 0;
  // Attachment 101 was recorded with hash "ccc" and the file on disk has changed since.
  t.mock.method(hub, "file", async (id) => ({
    data_url: `data:image/png;base64,file${id}read${++reads}`, sha256: id === 101 ? "changed" : "ccc",
  }));
  const root = createRoot(document.getElementById("root"));
  t.after(() => act(async () => root.unmount()));
  const show = (items) => act(async () => root.render(createElement(MessageImages, { images: items, onOpen() {} })));

  await show([image({ id: 101, sha256: "ccc" })]);
  assert.equal(src(), "data:image/png;base64,file101read1");

  await show([image({ id: 102, sha256: "ccc" })]);
  assert.equal(src(), "data:image/png;base64,file102read2");
});

test("attachments with equal hashes do not share a thumbnail when one file has changed", async (t) => {
  // Attachment 201 still matches hash "ddd"; the file behind 202 was overwritten after it was attached.
  t.mock.method(hub, "file", async (id) => ({
    data_url: `data:image/png;base64,file${id}`, sha256: id === 201 ? "ddd" : "changed",
  }));
  const root = createRoot(document.getElementById("root"));
  t.after(() => act(async () => root.unmount()));
  const show = (items) => act(async () => root.render(createElement(MessageImages, { images: items, onOpen() {} })));

  await show([image({ id: 201, sha256: "ddd" })]);
  await show([image({ id: 202, sha256: "ddd" })]);
  assert.equal(src(), "data:image/png;base64,file202");
});

test("a large photo is shown and kept as a small copy", async (t) => {
  let reads = 0;
  t.mock.method(hub, "file", async () => ({ data_url: `data:image/jpeg;base64,original${++reads}`, sha256: "photo" }));
  globalThis.Image = class {
    naturalWidth = 4000;
    naturalHeight = 3000;
    async decode() {}
  };
  t.after(() => { delete globalThis.Image; });
  const createElementOf = document.createElement.bind(document);
  t.mock.method(document, "createElement", (tag, ...rest) => tag === "canvas"
    ? { getContext: () => ({ drawImage() {} }), toDataURL: () => "data:image/webp;base64,small" }
    : createElementOf(tag, ...rest));
  const root = createRoot(document.getElementById("root"));
  t.after(() => act(async () => root.unmount()));
  const show = (items) => act(async () => root.render(createElement(MessageImages, { images: items, onOpen() {} })));

  await show([image({ id: 301, sha256: "photo", mime: "image/jpeg" })]);
  assert.equal(src(), "data:image/webp;base64,small");

  await show([]);
  await show([image({ id: 301, sha256: "photo", mime: "image/jpeg" })]);
  assert.equal(src(), "data:image/webp;base64,small");
  assert.equal(reads, 1);
});

test("a file card for an artboard opens Canvas instead of the file viewer", async (t) => {
  const root = createRoot(document.getElementById("root"));
  t.after(() => act(async () => root.unmount()));
  const opened = [];
  const viewed = [];
  const board = image({ id: 31, name: "Login.html", path: ".strix/canvas/Flow/Login.html", mime: "text/html" });
  const notes = image({ id: 32, name: "notes.md", path: "docs/notes.md", mime: "text/markdown" });
  const show = (opener) => act(async () => root.render(createElement(OpenCanvasContext.Provider, { value: opener },
    createElement(MessageAttachments, { items: [board, notes], onOpen: (f) => viewed.push(f.id) }),
  )));
  const cards = () => [...document.querySelectorAll(".card-file")];

  await show({ folder: null, open: (ref) => opened.push(ref) });
  await act(async () => cards()[0].click());
  await act(async () => cards()[1].click());
  assert.deepEqual(opened, [{ page: "Flow", file: "Login.html" }]);
  assert.deepEqual(viewed, [32]);

  // Outside a room the same card opens the file.
  await show(null);
  await act(async () => cards()[0].click());
  assert.deepEqual(viewed, [32, 31]);
});

test("several images collapse into one stack that fans out into tiles and back", async (t) => {
  const read = [];
  t.mock.method(hub, "file", async (id) => {
    read.push(id);
    return { data_url: `data:image/png;base64,file${id}`, sha256: `stack${id}` };
  });
  const focused = [];
  window.HTMLElement.prototype.focus = function () { focused.push(this); };
  t.after(() => { delete window.HTMLElement.prototype.focus; });
  const root = createRoot(document.getElementById("root"));
  t.after(() => act(async () => root.unmount()));
  const opened = [];
  const images = [401, 402, 403, 404].map((id) => image({ id, name: `${id}.png`, sha256: `stack${id}` }));
  const buttons = () => [...document.querySelectorAll("button")];
  const tiles = () => [...document.querySelectorAll(".msg-img-btn")];

  await act(async () => root.render(createElement(MessageImages, { images, onOpen: (f) => opened.push(f) })));
  assert.equal(buttons().length, 1);
  assert.equal(buttons()[0].getAttribute("aria-label"), "Show 4 images");
  assert.equal(buttons()[0].getAttribute("aria-expanded"), "false");
  assert.deepEqual(read, [401, 402, 403]);
  assert.equal(focused.length, 0);

  await act(async () => buttons()[0].click());
  assert.deepEqual(tiles().map((tile) => tile.getAttribute("aria-label")), ["401.png", "402.png", "403.png", "404.png"]);
  assert.equal(focused.at(-1), tiles()[0]);

  await act(async () => tiles()[1].click());
  assert.deepEqual(opened, [images[1]]);
  assert.equal(tiles().length, 4);

  const collapse = buttons().find((button) => button.textContent === "Collapse");
  assert.equal(collapse.getAttribute("aria-expanded"), "true");
  await act(async () => collapse.click());
  assert.equal(buttons().length, 1);
  assert.equal(focused.at(-1), buttons()[0]);
});

test("a stack starts expanded when the preview shows one of its images", async (t) => {
  t.mock.method(hub, "file", async () => ({}));
  const root = createRoot(document.getElementById("root"));
  t.after(() => act(async () => root.unmount()));
  const images = [image({ id: 501 }), image({ id: 502 })];

  await act(async () => root.render(createElement(OpenPreviewContext.Provider, { value: { activeKey: "a502", open() {} } },
    createElement(MessageImages, { images, onOpen() {} }),
  )));
  const pressed = [...document.querySelectorAll(".msg-img-btn")].map((tile) => tile.getAttribute("aria-pressed"));
  assert.deepEqual(pressed, ["false", "true"]);
});

test("a message with only images has no empty bubble", async (t) => {
  t.mock.method(hub, "file", async () => ({}));
  const root = createRoot(document.getElementById("root"));
  t.after(() => act(async () => root.unmount()));
  const attached = splitAttachments([image({ id: 601 }), image({ id: 602, linked: true })]);
  assert.deepEqual([attached.images.map((f) => f.id), attached.files.map((f) => f.id)], [[601], [602]]);
  const show = (children) => act(async () => root.render(createElement(UserMessage, {
    body: "", onOpenFile() {}, images: createElement(MessageImages, { images: attached.images, onOpen() {} }),
  }, children)));

  await show(false);
  assert.ok(document.querySelector(".me .msg-img-btn"));
  assert.equal(document.querySelector(".bubble"), null);

  await show(createElement(MessageAttachments, { items: attached.files, onOpen() {} }));
  assert.ok(document.querySelector(".bubble .card-file"));
});
