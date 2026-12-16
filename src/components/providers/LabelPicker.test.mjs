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
    for (const [compact, closed, popover] of [[false, "lab add", /^label-pop/], [true, "lab-sm is-add", /^label-inline$/]]) {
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
  } finally {
    await act(async () => root.unmount());
    client.clear();
  }
});
