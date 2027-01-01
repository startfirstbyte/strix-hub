// Locks how the image stage fits, measures and reports an image. Run: npm test.
import assert from "node:assert/strict";
import { after, before, test } from "node:test";
import { parseHTML } from "linkedom";
import { act, createElement } from "react";
import { createServer } from "vite";

const { window, document } = parseHTML("<html><body><div id='root'></div></body></html>");
const observers = [];
const globals = {
  window, document, IS_REACT_ACT_ENVIRONMENT: true,
  ResizeObserver: class {
    constructor(callback) { observers.push(callback); }
    observe() {}
    disconnect() {}
  },
};
const previous = new Map();
let server, ImageStage, createRoot;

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
  ({ default: ImageStage } = await server.ssrLoadModule("/src/components/workspace/preview/ImageStage.tsx"));
  ({ createRoot } = await import("react-dom/client"));
});

after(async () => {
  await server?.close();
  for (const [name, descriptor] of previous) {
    if (descriptor) Object.defineProperty(globalThis, name, descriptor);
    else delete globalThis[name];
  }
});

/** Mounts the stage and gives it a size, as the browser's layout would. */
async function mount(t, props, stageSize = { width: 400, height: 300 }) {
  observers.length = 0;
  const root = createRoot(document.getElementById("root"));
  t.after(() => act(async () => root.unmount()));
  await act(async () => root.render(createElement(ImageStage, { src: "a.png", name: "a", path: "/a.png", ...props })));
  const stage = document.querySelector(".pv-stage");
  Object.defineProperties(stage, {
    clientWidth: { configurable: true, get: () => stageSize.width },
    clientHeight: { configurable: true, get: () => stageSize.height },
  });
  await act(async () => observers[0]());
  return stage;
}

const zoom = () => document.querySelector(".pv-zoom").textContent;
const foot = () => document.querySelector(".pv-foot")?.textContent.replace(/<!-- -->/g, "");
const imageStyle = () => document.querySelector("img").getAttribute("style");

test("a known size fits by its tighter side and never grows past 100%", async (t) => {
  await mount(t, { dimensions: { width: 100, height: 600 } });
  assert.equal(zoom(), "50%");
  assert.match(imageStyle(), /width:\s*50px.*height:\s*300px/);
  assert.equal(foot(), "100 × 600 px");
});

test("a small image stays at 100% and cannot be panned", async (t) => {
  const stage = await mount(t, { dimensions: { width: 100, height: 100 } });
  assert.equal(zoom(), "100%");
  assert.equal(stage.getAttribute("class"), "pv-body pv-stage");
});

test("one pixel of overflow is not pannable, two are", async (t) => {
  const stage = await mount(t, { dimensions: { width: 401, height: 100 } }, { width: 400, height: 300 });
  await act(async () => [...document.querySelectorAll("button")].find((b) => b.textContent === "100%").click());
  assert.equal(stage.classList.contains("is-pannable"), false);
  await act(async () => document.querySelector('[aria-label="Zoom in"]').click());
  assert.equal(stage.classList.contains("is-pannable"), true);
});

test("an empty size neither scales nor reports pixels beyond its own", async (t) => {
  const stage = await mount(t, { dimensions: { width: 0, height: 0 }, plain: true });
  assert.equal(zoom(), "100%");
  assert.equal(stage.getAttribute("class"), "pv-body pv-stage is-plain");
  assert.equal(foot(), "0 × 0 px");
});

test("without a given size the loaded image is measured", async (t) => {
  await mount(t, {});
  assert.equal(zoom(), "100%");
  assert.equal(foot(), undefined);
  assert.equal(imageStyle(), null);
  const image = document.querySelector("img");
  Object.defineProperties(image, { naturalWidth: { value: 800 }, naturalHeight: { value: 300 } });
  await act(async () => image.dispatchEvent(new window.Event("load")));
  assert.equal(zoom(), "50%");
  assert.equal(foot(), "800 × 300 px");
});

test("an image that fails to load says so", async (t) => {
  await mount(t, {});
  await act(async () => document.querySelector("img").dispatchEvent(new window.Event("error")));
  assert.equal(document.querySelector("img"), null);
  assert.equal(document.querySelector(".pv-stage .err").textContent, "Unable to display image.");
});
