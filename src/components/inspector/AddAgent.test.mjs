import assert from "node:assert/strict";
import test from "node:test";
import { parseHTML } from "linkedom";
import { act, createElement } from "react";
import { createServer } from "vite";

test("Add agent submits the explicit model and effort after a catalog refresh", async (t) => {
  const { window, document } = parseHTML("<html><body><div id='root'></div></body></html>");
  const globals = { window, document, IS_REACT_ACT_ENVIRONMENT: true };
  for (const [name, value] of Object.entries(globals)) {
    const descriptor = Object.getOwnPropertyDescriptor(globalThis, name);
    Object.defineProperty(globalThis, name, { configurable: true, writable: true, value });
    t.after(() => {
      if (descriptor) Object.defineProperty(globalThis, name, descriptor);
      else delete globalThis[name];
    });
  }

  const launches = [];
  const cli = (models) => ({ provider: "claude", path: "claude", models });
  window.__TAURI_INTERNALS__ = {
    async invoke(command, { path, body }) {
      assert.equal(command, "api");
      switch (path) {
        case "/roles": return [{ id: 1, name: "Coder" }];
        case "/providers": return [cli(["sonnet", "opus"])];
        case "/providers?refresh=1": return [cli(["haiku"])];
        case "/rooms/project/agents": launches.push(body); return { id: 1 };
        default: assert.fail(`Unexpected API path: ${path}`);
      }
    },
  };

  const server = await createServer({
    configFile: false,
    optimizeDeps: { noDiscovery: true },
    server: { middlewareMode: true, watch: null, ws: false },
  });
  t.after(() => server.close());
  const { default: AddAgent } = await server.ssrLoadModule("/src/components/inspector/AddAgent.tsx");
  const { createRoot } = await import("react-dom/client");
  const root = createRoot(document.getElementById("root"));
  try {
    await act(async () => {
      root.render(createElement(AddAgent, {
        room: { code: "project", folder: "project" },
        hasMaster: false,
        onAdded() {},
        onClose() {},
      }));
    });

    const button = (label) => [...document.querySelectorAll("button")]
      .find((button) => (button.getAttribute("aria-label") ?? button.textContent) === label);
    const model = document.querySelector("select:not(#aa-role)");
    assert.equal(model.value, "sonnet");
    await act(async () => {
      model.querySelector('[value="opus"]').selected = true;
      model.dispatchEvent(new window.Event("change", { bubbles: true }));
    });
    await act(async () => button("Med").click());
    await act(async () => button("Refresh models").click());

    assert.ok(model.querySelector('[value="haiku"]'));
    assert.equal(model.value, "opus");
    assert.equal(button("Med").getAttribute("aria-pressed"), "true");
    await act(async () => button("Add").click());
    assert.deepEqual(launches, [{ provider: "claude", role: "Coder", model: "opus", effort: "medium" }]);

    await act(async () => button("Codex").click());
    await act(async () => button("Claude").click());
    assert.equal(document.querySelector("select:not(#aa-role)").value, "haiku");
    assert.equal(button("High").getAttribute("aria-pressed"), "true");
  } finally {
    await act(async () => root.unmount());
  }
});
