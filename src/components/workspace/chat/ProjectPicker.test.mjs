// Locks the project file picker: its rows, notes, read states and keyboard. Run: npm test.
import assert from "node:assert/strict";
import { after, before, beforeEach, test } from "node:test";
import { parseHTML } from "linkedom";
import { act, createElement } from "react";
import { createServer } from "vite";

const { window, document } = parseHTML("<html><body><div id='root'></div></body></html>");
document.oninput = null;
// linkedom has no dialog API and keeps no focus.
window.HTMLElement.prototype.showModal = function showModal() {
  this.setAttribute("open", "");
};
let focused = null;
window.HTMLElement.prototype.focus = function focus() {
  // eslint-disable-next-line @typescript-eslint/no-this-alias -- record which element was focused
  focused = this;
};

const globals = { window, document, IS_REACT_ACT_ENVIRONMENT: true };
const previous = new Map();
let server, ProjectPicker, hub, createRoot;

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
  ({ default: ProjectPicker } = await server.ssrLoadModule("/src/components/workspace/chat/ProjectPicker.tsx"));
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

beforeEach(() => {
  focused = null;
});

const file = (path, over = {}) => ({ path, name: path.split("/").at(-1), dir: false, bytes: 2, ...over });
const folder = (path) => file(path, { dir: true, bytes: undefined });
const LARGE = 26 * 1024 * 1024;
const TREE = {
  "": [
    folder("src"),
    file("huge.bin", { bytes: LARGE, sensitive: true }),
    file("a.md"),
    file(".env", { sensitive: true, ignored: true }),
    file("build.log", { ignored: true }),
  ],
  src: [folder("src/lib"), file("src/b.ts")],
  "src/lib": [],
};

const wait = (ms = 5) => act(async () => new Promise((resolve) => setTimeout(resolve, ms)));
const all = (selector) => Array.from(document.querySelectorAll(selector));
const rows = () => all("[data-project-row]");
const row = (name) => rows().find((item) => item.querySelector(".project-file-name").textContent === name);
const search = () => document.querySelector('[aria-label="Search project files"]');
const crumbs = () => all(".project-picker-breadcrumb button").map((item) => [item.textContent, item.getAttribute("aria-current")]);
const addButton = () => all("button").find((item) => item.textContent === "Add files");
const count = () => document.querySelector(".project-picker-footer b").textContent;
const click = async (element) => {
  await act(async () => element.dispatchEvent(new window.Event("click", { bubbles: true })));
  await wait();
};
async function press(element, key, fields = {}) {
  const event = new window.Event("keydown", { bubbles: true, cancelable: true });
  Object.assign(event, { key, ...fields });
  await act(async () => element.dispatchEvent(event));
  await wait();
  return event;
}

async function mount(t, read = async (_code, dir) => ({ entries: TREE[dir], truncated: false })) {
  const reads = t.mock.method(hub, "projectFiles", read);
  const added = [];
  let closed = 0;
  const root = createRoot(document.getElementById("root"));
  t.after(() => act(async () => root.unmount()));
  await act(async () => root.render(createElement(ProjectPicker, {
    code: "demo", onAdd: (files) => added.push(files.map((item) => item.path)), onClose: () => closed++,
  })));
  await wait();
  return { reads, added, closed: () => closed };
}

test("opens as a dialog with the search focused and one row per entry", async (t) => {
  const { reads } = await mount(t);

  assert.equal(document.querySelector("dialog").getAttribute("open"), "");
  assert.equal(focused, search());
  assert.deepEqual(reads.mock.calls[0].arguments, ["demo", "", "", false]);
  assert.deepEqual(rows().map((item) => [
    item.querySelector(".project-file-name").textContent,
    item.querySelector("small")?.textContent ?? "",
    item.getAttribute("aria-pressed"),
    item.getAttribute("data-folder"),
    item.hasAttribute("disabled"),
  ]), [
    ["src", "", null, "src", false],
    ["huge.bin", "Exceeds 25 MB", "false", null, true],
    ["a.md", "", "false", null, false],
    [".env", "Sensitive", "false", null, false],
    ["build.log", "Ignored", "false", null, false],
  ]);
  assert.equal(row("src").querySelector(".project-picker-check"), null);
  assert.ok(row("src").querySelector(".project-picker-indent"));
  assert.ok(row("src").querySelector(".project-picker-open"));
  assert.equal(row("a.md").querySelector(".project-picker-open"), null);
  assert.equal(row("a.md").querySelector(".project-file-name").getAttribute("title"), "a.md");
  assert.deepEqual(crumbs(), [["Project", "location"]]);
});

test("a click picks or drops a file, and Add files sends them in the order picked", async (t) => {
  const { added } = await mount(t);
  assert.equal(count(), "0 selected");
  assert.equal(addButton().disabled, true);

  await click(row(".env"));
  await click(row("a.md"));
  assert.equal(row("a.md").getAttribute("aria-pressed"), "true");
  assert.ok(row("a.md").querySelector(".project-picker-check svg"));
  assert.equal(count(), "2 selected");
  await click(row("a.md"));
  assert.equal(row("a.md").getAttribute("aria-pressed"), "false");
  assert.equal(row("a.md").querySelector(".project-picker-check svg"), null);
  await click(row("a.md"));
  await click(row("huge.bin"));
  assert.equal(count(), "2 selected", "a file over the limit cannot be picked");

  await click(addButton());
  assert.deepEqual(added, [[".env", "a.md"]]);
});

test("the arrow keys walk the enabled rows and stop at both ends", async (t) => {
  await mount(t);

  assert.equal((await press(search(), "ArrowDown")).defaultPrevented, true);
  assert.equal(focused, row("src"));
  await press(row("src"), "ArrowDown");
  assert.equal(focused, row("a.md"), "the disabled row is skipped");
  await press(row("build.log"), "ArrowDown");
  assert.equal(focused, row("build.log"));
  await press(row("a.md"), "ArrowUp");
  assert.equal(focused, row("src"));
  await press(row("src"), "ArrowUp");
  assert.equal(focused, row("src"));
  await press(search(), "ArrowUp");
  assert.equal(focused, row("src"));
});

test("Right opens the focused folder and Left goes up, only where there is somewhere to go", async (t) => {
  const { reads } = await mount(t);

  assert.equal((await press(row("a.md"), "ArrowRight")).defaultPrevented, false);
  assert.equal((await press(search(), "ArrowRight")).defaultPrevented, false);
  assert.equal((await press(row("a.md"), "ArrowLeft")).defaultPrevented, false, "the project root has no parent");

  focused = null;
  assert.equal((await press(row("src"), "ArrowRight")).defaultPrevented, true);
  assert.equal(focused, search());
  assert.deepEqual(reads.mock.calls.at(-1).arguments, ["demo", "src", "", false]);
  assert.deepEqual(crumbs(), [["Project", null], ["src", "location"]]);
  assert.equal((await press(search(), "ArrowLeft")).defaultPrevented, false, "the caret keeps Left in the search");

  await press(row("lib"), "ArrowRight");
  assert.deepEqual(crumbs(), [["Project", null], ["src", null], ["lib", "location"]]);
  await click(all(".project-picker-breadcrumb button")[1]);
  assert.deepEqual(crumbs(), [["Project", null], ["src", "location"]]);

  assert.equal((await press(row("b.ts"), "ArrowLeft")).defaultPrevented, true);
  assert.deepEqual(crumbs(), [["Project", "location"]]);
});

test("Ctrl or Cmd with Enter adds the selection, and composing keys are ignored", async (t) => {
  const { added } = await mount(t);

  assert.equal((await press(search(), "Enter", { ctrlKey: true })).defaultPrevented, false);
  assert.deepEqual(added, []);
  await click(row("a.md"));
  assert.equal((await press(search(), "Enter")).defaultPrevented, false);
  assert.equal((await press(search(), "Enter", { ctrlKey: true, isComposing: true })).defaultPrevented, false);
  assert.equal((await press(search(), "ArrowDown", { isComposing: true })).defaultPrevented, false);
  assert.deepEqual(added, []);
  assert.equal((await press(search(), "Enter", { ctrlKey: true })).defaultPrevented, true);
  assert.equal((await press(row("a.md"), "Enter", { metaKey: true })).defaultPrevented, true);
  assert.deepEqual(added, [["a.md"], ["a.md"]]);
});

test("searching and showing ignored files read again, and opening a folder clears the search", async (t) => {
  const { reads, closed } = await mount(t);

  Object.getOwnPropertyDescriptor(Object.getPrototypeOf(search()), "value").set.call(search(), " b ");
  search().type = "text";
  await act(async () => search().dispatchEvent(new window.Event("input", { bubbles: true })));
  await wait(220);
  assert.deepEqual(reads.mock.calls.at(-1).arguments, ["demo", "", "b", false]);

  await click(row("src"));
  assert.equal(search().value, "");
  assert.deepEqual(reads.mock.calls.at(-1).arguments, ["demo", "src", "", false]);

  const ignored = document.querySelector('[role="switch"]');
  ignored.type = "checkbox";
  ignored.checked = true;
  await click(ignored);
  assert.deepEqual(reads.mock.calls.at(-1).arguments, ["demo", "src", "", true]);

  await click(document.querySelector('[aria-label="Close"]'));
  assert.equal(closed(), 1);
});

test("shows loading, failure, empty and truncated reads apart", async (t) => {
  const answer = Promise.withResolvers();
  await mount(t, () => answer.promise);
  const results = () => document.querySelector(".project-picker-results");
  assert.equal(results().getAttribute("aria-busy"), "true");
  assert.equal(results().textContent, "Loading files…");

  await act(async () => answer.resolve({ entries: [], truncated: true }));
  assert.equal(results().getAttribute("aria-busy"), "false");
  assert.equal(results().textContent, "No files found. Ignored files are hidden.");
  assert.match(document.querySelector("dialog").textContent, /Showing the first 200 results/);
});

test("names a failed read without calling the folder empty", async (t) => {
  await mount(t, async () => { throw new Error("no folder"); });

  assert.equal(document.querySelector('[role="alert"]').textContent, "Error: no folder");
  assert.equal(document.querySelector(".project-picker-results").textContent, "Error: no folder");
});
