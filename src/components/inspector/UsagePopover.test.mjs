// Locks the usage popover's states and the header button's warning. Run: npm test.
import assert from "node:assert/strict";
import { test } from "node:test";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { mockIPC } from "@tauri-apps/api/mocks";
import { parseHTML } from "linkedom";
import { act, createElement } from "react";
import { createServer } from "vite";
import { hasReset, resetText, usageAlert, usageLevel, windowName } from "./usage.ts";

const window5h = (used_percent, resets_at = null) => ({ window_minutes: 300, used_percent, resets_at });
const read = (provider, overrides) => ({
  provider, status: "ok", plan: null, groups: [], checked_at: 1_800_000_000, message: null, ...overrides,
});

test("marks windows near or at their limit until they reset", () => {
  const now = 1_800_000_000_000;
  assert.deepEqual([79, 80, 99, 100].map(usageLevel), [null, "warn", "warn", "err"]);
  assert.deepEqual([300, 10080, 4320].map(windowName), ["5 hours", "Week", "3 days"]);
  assert.equal(hasReset(window5h(50, now / 1000), now), true);
  assert.match(resetText(window5h(100, now / 1000 + 3600), now), /^Limit reached · resets /);
  assert.match(resetText(window5h(10, now / 1000 - 60), now), /^Window reset at /);

  const usages = [
    { title: "Claude", usage: read("claude", { groups: [{ name: null, note: null, windows: [window5h(85)] }] }) },
    { title: "Codex", usage: read("codex", { groups: [{ name: null, note: null, windows: [window5h(100, 1)] }] }) },
  ];
  assert.deepEqual(usageAlert(usages, now), { level: "warn", text: "Claude 5 hours: 85% used" });
  assert.equal(usageAlert([usages[1]], now), null);
});

test("shows each provider's state, refreshes on demand and closes with Escape", async (t) => {
  const { window, document } = parseHTML("<html><body><div id='root'></div></body></html>");
  let focused = null;
  // linkedom has no focus, so record which element asked for it.
  // eslint-disable-next-line @typescript-eslint/no-this-alias
  window.HTMLElement.prototype.focus = function () { focused = this; };
  for (const [name, value] of Object.entries({ window, document, IS_REACT_ACT_ENVIRONMENT: true })) {
    const descriptor = Object.getOwnPropertyDescriptor(globalThis, name);
    Object.defineProperty(globalThis, name, { configurable: true, writable: true, value });
    t.after(() => {
      if (descriptor) Object.defineProperty(globalThis, name, descriptor);
      else delete globalThis[name];
    });
  }
  const paths = [];
  const replies = {
    claude: read("claude", { status: "signed_out", message: "Sign in required." }),
    antigravity: read("antigravity", { status: "not_installed", message: "Not installed." }),
    codex: read("codex", { plan: "Plus", groups: [{ name: null, note: null, windows: [window5h(100)] }] }),
  };
  mockIPC((_command, { path }) => {
    paths.push(path);
    return replies[path.split("/")[2]];
  });

  const server = await createServer({
    configFile: false,
    optimizeDeps: { noDiscovery: true },
    server: { middlewareMode: true, watch: null, ws: false },
  });
  t.after(() => server.close());
  const { default: UsageButton } = await server.ssrLoadModule("/src/components/workspace/room/UsageButton.tsx");
  const { createRoot } = await import("react-dom/client");
  const root = createRoot(document.getElementById("root"));
  const client = new QueryClient();
  let opened = false;
  let connections = 0;
  const render = () => act(async () => root.render(createElement(QueryClientProvider, { client },
    createElement(UsageButton, {
      open: opened,
      setOpen: (next) => { opened = (typeof next === "function" ? next(opened ? "usage" : null) : next) === "usage"; },
      onOpenConnections: () => { connections++; },
    }))));
  const settle = () => act(async () => new Promise((resolve) => setTimeout(resolve, 20)));
  const toggle = () => document.querySelector(".usage-toggle");
  const dialog = () => document.querySelector("#usage-popover");
  const section = (name) => dialog().querySelector(`[aria-label="${name}"]`);

  try {
    await render();
    await settle();
    assert.equal(toggle().getAttribute("aria-label"), "Usage, Codex 5 hours: limit reached");
    assert.ok(toggle().querySelector(".dot-sm.is-err"));

    await act(async () => toggle().click());
    await render();
    assert.equal(focused, dialog());
    assert.match(section("Claude").textContent, /Sign in required\./);
    assert.match(section("Antigravity").textContent, /Not installed\./);
    assert.match(section("Codex").textContent, /Plus.*100% used/);
    assert.equal(section("Codex").querySelector("[role='meter']").getAttribute("aria-valuenow"), "100");
    await act(async () => section("Claude").querySelector("button").click());
    assert.equal(connections, 1);

    paths.length = 0;
    await act(async () => dialog().querySelector("[aria-label='Refresh usage']").click());
    await settle();
    assert.deepEqual(paths.sort(), [
      "/providers/antigravity/usage?refresh=1",
      "/providers/claude/usage?refresh=1",
      "/providers/codex/usage?refresh=1",
    ]);

    await act(async () => {
      document.dispatchEvent(Object.assign(new window.Event("keydown", { bubbles: true, cancelable: true }), { key: "Escape" }));
    });
    await render();
    assert.equal(dialog(), null);
    assert.equal(focused, toggle());
  } finally {
    await act(async () => root.unmount());
    client.clear();
  }
});
