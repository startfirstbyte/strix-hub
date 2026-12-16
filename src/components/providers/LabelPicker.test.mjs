// Locks the classes and empty-list messages of the label picker. Run: npm test.
import assert from "node:assert/strict";
import { test } from "node:test";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { parseHTML } from "linkedom";
import { act, createElement } from "react";
import { createServer } from "vite";

test("opens with compact or wide classes, explains an empty list and resets when reopened", async (t) => {
  const { window, document } = parseHTML("<html><body><div id='root'></div></body></html>");
  document.oninput = null;
  window.HTMLElement.prototype.scrollIntoView = () => {};
  window.HTMLElement.prototype.getBoundingClientRect = () => ({ left: 0, right: 0 });
  for (const [name, value] of Object.entries({ window, document, IS_REACT_ACT_ENVIRONMENT: true })) {
    const descriptor = Object.getOwnPropertyDescriptor(globalThis, name);
    Object.defineProperty(globalThis, name, { configurable: true, writable: true, value });
    t.after(() => {
      if (descriptor) Object.defineProperty(globalThis, name, descriptor);
      else delete globalThis[name];
    });
  }
  const server = await createServer({
    configFile: false,
    optimizeDeps: { noDiscovery: true },
    server: { middlewareMode: true, watch: null, ws: false },
  });
  t.after(() => server.close());
  const { default: LabelPicker } = await server.ssrLoadModule("/src/components/providers/LabelPicker.tsx");
  const { createRoot } = await import("react-dom/client");
  const { hub } = await server.ssrLoadModule("/src/lib/api.ts");
  const root = createRoot(document.getElementById("root"));
  const client = new QueryClient();
  const labels = [{ id: 1, name: "Code", builtin: true, writes_code: true, instructions: "" }];
  const render = (compact) => act(async () => root.render(createElement(QueryClientProvider, { client },
    createElement(LabelPicker, {
      key: String(compact), allLabels: labels, selectedIds: [], providerName: "Claude", compact,
      onToggle() {}, onLabelCreated() {},
    }))));
  const add = () => document.querySelector("button[aria-haspopup='dialog']");
  const click = () => act(async () => add().click());
  const input = () => document.querySelector("input[role='combobox']");
  const empty = () => document.querySelector("[role='listbox'] p")?.textContent;
  const type = (text) => act(async () => {
    const field = input();
    field.type = "text";
    Object.getOwnPropertyDescriptor(Object.getPrototypeOf(field), "value").set.call(field, text);
    field.dispatchEvent(new window.Event("input", { bubbles: true }));
  });

  try {
    for (const [compact, closed, popover] of [[false, "lab add", /^label-pop/], [true, "lab-sm is-add", /^lab-menu$/]]) {
      await render(compact);
      assert.equal(add().getAttribute("class"), closed);
      await click();
      assert.equal(add().getAttribute("class"), `${closed} open`);
      assert.match(document.querySelector("[role='dialog']").getAttribute("class"), popover);
      assert.equal(empty(), "Type a name to create a new label.");
      await type("x".repeat(31));
      assert.equal(empty(), "Label name must be 30 characters or less.");
      await type("code");
      assert.equal(empty(), "Label already exists.");
      await click();
      await click();
      assert.equal(input().value ?? "", "");
      assert.equal(empty(), "Type a name to create a new label.");
      await click();
    }

    // A compact picker keeps the four default labels on the row and lists the rest, checked when chosen, in its menu.
    const all = ["Planning", "Code", "Design", "Design review", "Code review", "Testing"].map((name, i) => ({
      id: i + 1, name, builtin: true, writes_code: name === "Code", instructions: "",
    }));
    await act(async () => root.render(createElement(QueryClientProvider, { client }, createElement(LabelPicker, {
      key: "pinned", allLabels: all, selectedIds: [6], providerName: "Claude", compact: true,
      onToggle() {}, onLabelCreated() {},
    }))));
    const chips = () => Array.from(document.querySelectorAll(".lab-sm[aria-pressed]"), (b) => b.textContent);
    assert.deepEqual(chips(), ["Planning", "Code", "Design", "Code review", "Testing"]);
    await click();
    assert.deepEqual(
      Array.from(document.querySelectorAll("[role='option']"), (o) => [o.textContent, o.getAttribute("aria-checked")]),
      [["Design review", "false"], ["Testing", "true"]],
    );
    await click();

    // Arrow keys move through the saved labels, Enter chooses one and Escape closes the popover.
    const toggled = [];
    const saved = ["Docs", "Deploy"].map((name, i) => ({
      id: i + 2, name, builtin: false, writes_code: false, instructions: "",
    }));
    await act(async () => root.render(createElement(QueryClientProvider, { client }, createElement(LabelPicker, {
      key: "keys", allLabels: [...labels, ...saved], selectedIds: [], providerName: "Claude",
      onToggle: (id) => toggled.push(id), onLabelCreated() {},
    }))));
    const press = (key) => act(async () => {
      input().dispatchEvent(Object.assign(new window.Event("keydown", { bubbles: true, cancelable: true }), { key }));
    });
    await click();
    await press("ArrowDown");
    await press("Enter");
    assert.deepEqual(toggled, [3]);
    assert.equal(input(), null);
    await click();
    await press("ArrowUp");
    await press("Enter");
    assert.deepEqual(toggled, [3, 3]);
    await click();
    await press("Escape");
    assert.equal(input(), null);

    // In the compact menu Enter turns a label on, and leaves one that is already on alone.
    const enterToggled = [];
    const reviews = ["Design review", "Testing"].map((name, i) => ({
      id: i + 20, name, builtin: true, writes_code: false, instructions: "",
    }));
    await act(async () => root.render(createElement(QueryClientProvider, { client }, createElement(LabelPicker, {
      key: "enter", allLabels: reviews, selectedIds: [20], providerName: "Claude", compact: true,
      onToggle: (id) => enterToggled.push(id), onLabelCreated() {},
    }))));
    await click();
    await press("Enter");
    assert.deepEqual(enterToggled, []);
    assert.equal(input(), null);
    await click();
    await type("test");
    await press("Enter");
    assert.deepEqual(enterToggled, [21]);

    // Creating a label: one request at a time, errors stay in the popover, success selects and closes it.
    const requests = [];
    t.mock.method(hub, "createLabel", (name) => {
      const request = Promise.withResolvers();
      requests.push({ name, ...request });
      return request.promise;
    });
    const created = [];
    await act(async () => root.render(createElement(QueryClientProvider, { client }, createElement(LabelPicker, {
      key: "create", allLabels: labels, selectedIds: [], providerName: "Claude",
      onToggle() {}, onLabelCreated: (label) => created.push(label.name),
    }))));
    const createButton = () => document.querySelector("[role='option']");
    const label = (name) => ({ id: 10 + requests.length, name, builtin: false, writes_code: false, instructions: "" });
    const alert = () => document.querySelector("[role='alert']")?.textContent;

    await click();
    await type("  Ops  ");
    await act(async () => createButton().click());
    await press("Enter");
    assert.deepEqual(requests.map((r) => r.name), ["Ops"]);
    assert.equal(createButton().textContent, 'Creating "Ops"…');
    await act(async () => requests[0].reject(new Error("Hub is down")));
    assert.equal(alert(), "Error: Hub is down");
    await type("Ops!");
    assert.equal(alert(), undefined);

    await press("Enter");
    await act(async () => requests[1].resolve(label("Ops!")));
    assert.deepEqual(created, ["Ops!"]);
    assert.equal(input(), null);

    // A request from an earlier opening must not close or mark a popover opened since.
    for (const settle of ["resolve", "reject"]) {
      await click();
      await type(`Slow ${settle}`);
      await press("Enter");
      await press("Escape");
      await click();
      await type("next");
      await act(async () => requests.at(-1)[settle](settle === "resolve" ? label("Slow resolve") : new Error("late")));
      assert.equal(input()?.value, "next", settle);
      assert.equal(alert(), undefined, settle);
      await press("Escape");
    }
    assert.deepEqual(created, ["Ops!", "Slow resolve"]);
  } finally {
    await act(async () => root.unmount());
    client.clear();
  }
});
