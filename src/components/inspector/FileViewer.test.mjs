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
  assert.deepEqual([...document.querySelectorAll(".fv-line.hit")].map((line) => line.textContent), ["2two\n", "3three\n"]);
});
