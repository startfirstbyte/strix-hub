import assert from "node:assert/strict";
import { test } from "node:test";
import { mockIPC, mockWindows } from "@tauri-apps/api/mocks";
import { ZOOM_LEVELS, savedZoom, stepZoom, zoomActionForKey } from "./zoom.ts";

function setGlobal(t, name, value) {
  const descriptor = Object.getOwnPropertyDescriptor(globalThis, name);
  Object.defineProperty(globalThis, name, { configurable: true, writable: true, value });
  t.after(() => descriptor ? Object.defineProperty(globalThis, name, descriptor) : delete globalThis[name]);
}

function memoryStorage(t) {
  const values = new Map();
  setGlobal(t, "localStorage", { getItem: key => values.get(key) ?? null, setItem: (key, value) => values.set(key, value) });
  return values;
}

/** A `window` that records its listeners, and a fresh module so the store starts from storage. */
async function loadZoom(t, name) {
  const listeners = [];
  setGlobal(t, "window", { addEventListener: (type, listener, options) => listeners.push({ type, listener, options }) });
  const zoom = await import(`./zoom.ts?${name}`);
  const dispatch = (eventType, init) => {
    const event = { ctrlKey: true, metaKey: false, defaultPrevented: false, ...init };
    event.preventDefault = () => { event.defaultPrevented = true; };
    for (const { type, listener } of listeners) if (type === eventType) listener(event);
    return event;
  };
  const press = (key, options) => dispatch("keydown", { key, altKey: false, ...options });
  const wheel = (deltaY, options) => dispatch("wheel", { deltaY, deltaMode: 0, ...options });
  return { zoom, listeners, press, wheel };
}

function mockDesktop(setZoom = () => {}) {
  const applied = [];
  mockWindows("main");
  mockIPC((command, args) => {
    assert.equal(command, "plugin:webview|set_webview_zoom");
    applied.push(args.value);
    return setZoom();
  });
  return applied;
}

const settled = () => new Promise(resolve => setImmediate(resolve));

test("zoom steps through the levels, stops at both ends and resets to 100%", () => {
  assert.equal(stepZoom(1, "in"), 1.1);
  assert.equal(stepZoom(1, "out"), 0.9);
  assert.equal(stepZoom(ZOOM_LEVELS.at(-1), "in"), 1.5);
  assert.equal(stepZoom(ZOOM_LEVELS[0], "out"), 0.8);
  assert.equal(stepZoom(1.5, "reset"), 1);
  assert.equal(stepZoom(0.8, "reset"), 1);
});

test("a saved level is restored, an unknown or unreadable one falls back to 100%", (t) => {
  const values = memoryStorage(t);
  assert.equal(savedZoom(), 1);
  values.set("strix.zoom", "1.25");
  assert.equal(savedZoom(), 1.25);
  for (const unknown of ["3", "1.2", "large", ""]) {
    values.set("strix.zoom", unknown);
    assert.equal(savedZoom(), 1, unknown);
  }
  globalThis.localStorage = { getItem() { throw new Error("blocked"); } };
  assert.equal(savedZoom(), 1);
});

test("only Ctrl or Cmd without Alt turns a key into a zoom action", () => {
  const action = (key, modifiers) => zoomActionForKey({ key, ctrlKey: false, metaKey: false, altKey: false, ...modifiers });
  for (const modifiers of [{ ctrlKey: true }, { metaKey: true }]) {
    assert.deepEqual(["=", "+", "-", "_", "0", "a"].map(key => action(key, modifiers)),
      ["in", "in", "out", "out", "reset", null]);
    assert.equal(action("=", { ...modifiers, altKey: true }), null);
  }
  assert.equal(action("=", {}), null);
  assert.equal(action("0", {}), null);
});

test("the desktop app applies the saved level and follows the shortcuts", async (t) => {
  const values = memoryStorage(t);
  values.set("strix.zoom", "1.25");
  const { zoom, press } = await loadZoom(t, "desktop");
  const applied = mockDesktop();
  const seen = [];
  const unsubscribe = zoom.subscribeZoom(() => seen.push(zoom.currentZoom()));
  zoom.installZoom(assert.fail);

  assert.equal(press("=").defaultPrevented, true);
  press("=");
  press("0");
  press("-");
  assert.equal(press("a").defaultPrevented, false);
  await settled();

  assert.deepEqual(applied, [1.25, 1.5, 1.5, 1, 0.9]);
  assert.deepEqual(seen, [1.5, 1.5, 1, 0.9]);
  assert.equal(values.get("strix.zoom"), "0.9");
  unsubscribe();
  zoom.changeZoom("in");
  assert.equal(seen.length, 4);
});

test("the listener leaves a shortcut that was already handled", async (t) => {
  const values = memoryStorage(t);
  const { zoom, press } = await loadZoom(t, "prevented");
  const applied = mockDesktop();
  zoom.installZoom(assert.fail);

  press("=", { defaultPrevented: true });
  await settled();

  assert.deepEqual(applied, [1]);
  assert.equal(zoom.currentZoom(), 1);
  assert.equal(values.has("strix.zoom"), false);
});

test("outside the desktop app the keys stay with the browser", async (t) => {
  memoryStorage(t);
  const { zoom, listeners, press } = await loadZoom(t, "browser");
  zoom.installZoom(assert.fail);

  assert.deepEqual(listeners.map(({ type }) => type), ["wheel"]);
  assert.equal(press("=").defaultPrevented, false);
});

test("outside the desktop app Ctrl+wheel is prevented without zooming", async (t) => {
  const values = memoryStorage(t);
  const { zoom, listeners, wheel } = await loadZoom(t, "browser-wheel");
  zoom.installZoom(assert.fail);

  assert.deepEqual(listeners[0].options, { passive: false });
  assert.equal(wheel(-120).defaultPrevented, true);
  assert.equal(zoom.currentZoom(), 1);
  assert.equal(values.has("strix.zoom"), false);
});

/** The desktop app at 100%, with the levels that each later event leads to. */
async function loadDesktopWheel(t, name) {
  memoryStorage(t);
  const loaded = await loadZoom(t, name);
  mockDesktop();
  loaded.zoom.installZoom(assert.fail);
  const seen = [];
  loaded.zoom.subscribeZoom(() => seen.push(loaded.zoom.currentZoom()));
  return { ...loaded, seen };
}

test("one wheel notch moves one level, up to zoom in and down to zoom out", async (t) => {
  const { wheel, seen } = await loadDesktopWheel(t, "wheel-notch");

  assert.equal(wheel(-120).defaultPrevented, true);
  wheel(-1000, { ctrlKey: false, metaKey: true });
  wheel(53);
  wheel(-3, { deltaMode: 1 });
  wheel(1, { deltaMode: 2 });
  wheel(0);

  assert.deepEqual(seen, [1.1, 1.25, 1.1, 1.25, 1.1]);
});

test("the wheel stops at the last level", async (t) => {
  const { wheel, seen } = await loadDesktopWheel(t, "wheel-end");

  for (let notch = 0; notch < 5; notch++) wheel(-120);

  assert.deepEqual(seen, [1.1, 1.25, 1.5]);
});

test("small wheel deltas add up to one level and start over after it", async (t) => {
  const { wheel, seen } = await loadDesktopWheel(t, "wheel-pinch");

  for (let i = 0; i < 4; i++) assert.equal(wheel(-4).defaultPrevented, true);
  wheel(0);
  assert.deepEqual(seen, []);
  wheel(-4);
  assert.deepEqual(seen, [1.1]);
  for (let i = 0; i < 4; i++) wheel(-4);
  assert.deepEqual(seen, [1.1]);
});

test("a change of wheel direction drops the leftover", async (t) => {
  const { wheel, seen } = await loadDesktopWheel(t, "wheel-direction");

  wheel(-15);
  wheel(15);
  assert.deepEqual(seen, []);
  wheel(5);
  assert.deepEqual(seen, [0.9]);
});

test("a wheel without Ctrl or Cmd, or already claimed, is left alone", async (t) => {
  const { wheel, seen } = await loadDesktopWheel(t, "wheel-ignored");

  assert.equal(wheel(-120, { ctrlKey: false }).defaultPrevented, false);
  wheel(-120, { defaultPrevented: true });

  assert.deepEqual(seen, []);
});

test("a rejected webview zoom is reported", async (t) => {
  memoryStorage(t);
  const { zoom } = await loadZoom(t, "rejected");
  mockDesktop(() => Promise.reject(new Error("not allowed")));
  const reported = [];
  zoom.installZoom(reason => reported.push(reason.message));
  await settled();

  assert.deepEqual(reported, ["not allowed"]);
});
