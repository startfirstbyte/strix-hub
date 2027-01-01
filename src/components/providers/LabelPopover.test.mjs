// Locks which options the label popover offers and what its keys do. Run: npm test.
import assert from "node:assert/strict";
import { after, before, test } from "node:test";
import { parseHTML } from "linkedom";
import { act, createElement, createRef } from "react";
import { createServer } from "vite";

const { window, document } = parseHTML("<html><body><div id='root'></div></body></html>");
document.oninput = null;
window.HTMLElement.prototype.scrollIntoView = () => {};
const globals = { window, document, IS_REACT_ACT_ENVIRONMENT: true };
const previous = new Map();
let server, LabelPopover, createRoot;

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
  ({ default: LabelPopover } = await server.ssrLoadModule("/src/components/providers/LabelPopover.tsx"));
  ({ createRoot } = await import("react-dom/client"));
});

after(async () => {
  await server?.close();
  for (const [name, descriptor] of previous) {
    if (descriptor) Object.defineProperty(globalThis, name, descriptor);
    else delete globalThis[name];
  }
});

const label = (id, name) => ({ id, name });

async function mount(t, overrides = {}) {
  const calls = [];
  const saved = [label(1, "Thiết kế"), label(2, "Testing")];
  const props = {
    allLabels: saved, candidates: saved, selectedSet: new Set(), providerName: "Claude", compact: false,
    alignLeft: false, anchorRef: createRef(), creating: false, error: null, inputRef: createRef(),
    onClearError: () => calls.push("clear"), onClose: () => calls.push("close"),
    onChoose: (l) => calls.push(`choose ${l.name}`), onCreate: (name) => calls.push(`create ${name}`),
    ...overrides,
  };
  const root = createRoot(document.getElementById("root"));
  t.after(() => act(async () => root.unmount()));
  await act(async () => root.render(createElement(LabelPopover, props)));
  return calls;
}

const input = () => document.querySelector("input");
const options = () => Array.from(document.querySelectorAll('[role="option"]'));
const selected = () => options().findIndex((o) => o.getAttribute("aria-selected") === "true");
const type = (text) => act(async () => {
  const field = input();
  field.type = "text";
  Object.getOwnPropertyDescriptor(Object.getPrototypeOf(field), "value").set.call(field, text);
  field.dispatchEvent(new window.Event("input", { bubbles: true }));
});
const press = async (key, fields = {}) => {
  const event = Object.assign(new window.Event("keydown", { bubbles: true, cancelable: true }), { key, ...fields });
  await act(async () => input().dispatchEvent(event));
  return event;
};

test("matches ignore case and accents and mark the matching part of the saved name", async (t) => {
  await mount(t);
  assert.equal(document.querySelector("h2").textContent, "Saved labels");
  assert.equal(document.querySelector("hr"), null);
  await type("  thiet ");
  assert.deepEqual(options().map((o) => o.textContent), ["Thiết kế", 'Create "thiet"']);
  assert.equal(document.querySelector("mark").textContent, "Thiết");
  assert.ok(document.querySelector("hr"));
  assert.equal(input().getAttribute("aria-activedescendant"), options()[0].id);
});

test("a name that is taken, too long or on two lines cannot be created", async (t) => {
  await mount(t, { candidates: [] });
  const offered = async (text) => {
    await type(text);
    return options().map((o) => o.textContent);
  };
  assert.deepEqual(await offered("TESTING"), []);
  assert.deepEqual(await offered("x".repeat(30)), [`Create "${"x".repeat(30)}"`]);
  assert.deepEqual(await offered("x".repeat(31)), []);
  assert.deepEqual(await offered("a\nb"), []);
  assert.deepEqual(await offered("a\rb"), []);
  assert.deepEqual(await offered("   "), []);
  assert.equal(input().getAttribute("aria-activedescendant"), null);
});

test("arrows wrap over the labels and the create row, and Enter uses the active one", async (t) => {
  const calls = await mount(t);
  await type("t");
  assert.equal(options().length, 3);
  assert.equal(selected(), 0);
  for (const [key, index] of [["ArrowUp", 2], ["ArrowDown", 0], ["ArrowDown", 1], ["ArrowDown", 2]]) {
    assert.equal((await press(key)).defaultPrevented, true);
    assert.equal(selected(), index, key);
  }
  await press("Enter");
  assert.equal(calls.at(-1), "create t");
  await press("ArrowUp");
  await press("Enter");
  assert.equal(calls.at(-1), "choose Testing");

  const count = calls.length;
  assert.equal((await press("Enter", { isComposing: true })).defaultPrevented, false);
  assert.equal((await press("a")).defaultPrevented, false);
  assert.equal(calls.length, count);
});

test("the compact menu checks chosen labels, and Enter on one closes without toggling it", async (t) => {
  const calls = await mount(t, { compact: true, selectedSet: new Set([1]) });
  assert.equal(document.querySelector("h2"), null);
  assert.deepEqual(options().map((o) => o.getAttribute("aria-checked")), ["true", "false"]);
  await press("Enter");
  assert.deepEqual(calls, ["close"]);
  await act(async () => options()[0].click());
  assert.equal(calls.at(-1), "choose Thiết kế", "a click still toggles it");
  await type("new");
  assert.equal(document.querySelector("hr"), null);
});

test("while a label is being created the row is disabled and Enter does not repeat it", async (t) => {
  const calls = await mount(t, { creating: true, candidates: [], error: "Nope" });
  await type("Ops");
  assert.equal(options()[0].disabled, true);
  assert.equal(options()[0].textContent, 'Creating "Ops"…');
  await press("Enter");
  assert.deepEqual(calls, ["clear"]);
  assert.equal(document.querySelector('[role="alert"]').textContent, "Nope");
  assert.equal((await press("Escape")).defaultPrevented, true);
  assert.equal(calls.at(-1), "close");
});
