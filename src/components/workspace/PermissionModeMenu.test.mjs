import assert from "node:assert/strict";
import test from "node:test";
import { parseHTML } from "linkedom";
import { act, createElement } from "react";
import { createServer } from "vite";

test("permission menu displays the saved mode and prevents unsupported selections", async (t) => {
  const { window, document } = parseHTML("<html><body><div id='root'></div></body></html>");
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
  const { default: PermissionModeMenu } = await server.ssrLoadModule("/src/components/workspace/PermissionModeMenu.tsx");
  const { createRoot } = await import("react-dom/client");
  const root = createRoot(document.getElementById("root"));
  const selections = [];
  const props = {
    limits: { manual: ["Codex CLI approvals are unavailable in Strix."] },
    notices: { auto: ["Claude Code uses Manual if Auto is unavailable."] },
    saving: false,
    onSelect: (mode) => selections.push(mode),
  };
  const trigger = () => document.querySelector('[aria-haspopup="menu"]');
  const options = () => Array.from(document.querySelectorAll('[role="menuitemradio"]'));
  try {
    await act(async () => root.render(createElement(PermissionModeMenu, { ...props, value: "auto" })));
    await act(async () => trigger().click());
    assert.equal(options().length, 4);
    assert.equal(options()[0].getAttribute("aria-checked"), "true");
    assert.equal(options()[0].getAttribute("aria-disabled"), "false");
    assert.match(options()[0].textContent, /Claude Code uses Manual/);
    assert.equal(options()[1].getAttribute("aria-disabled"), "true");
    assert.match(options()[1].textContent, /Codex CLI approvals/);
    await act(async () => options()[1].click());
    assert.deepEqual(selections, []);

    // WebKit can blur the focused option without focusing the pressed button.
    await act(async () => options()[3].dispatchEvent(new window.Event("pointerdown", { bubbles: true })));
    await act(async () => options()[0].dispatchEvent(new window.Event("focusout", { bubbles: true })));
    assert.equal(options().length, 4, "The menu must survive until the click");
    await act(async () => options()[3].click());
    assert.deepEqual(selections, ["plan"]);
    assert.equal(trigger().getAttribute("aria-label"), "Permission mode: Auto");
    assert.equal(options().length, 0);

    await act(async () => root.render(createElement(PermissionModeMenu, { ...props, value: "plan" })));
    assert.equal(trigger().getAttribute("aria-label"), "Permission mode: Plan");
    await act(async () => trigger().click());
    await act(async () => options()[0].click());
    assert.deepEqual(selections, ["plan", "auto"]);
    for (const type of ["pointerdown", "focusin"]) {
      await act(async () => trigger().click());
      await act(async () => document.body.dispatchEvent(new window.Event(type, { bubbles: true })));
      assert.equal(options().length, 0, `Outside ${type} dismisses the menu`);
    }
  } finally {
    await act(async () => root.unmount());
  }
});
