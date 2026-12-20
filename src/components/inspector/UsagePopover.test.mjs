// Locks the usage popover's states and the header button's warning. Run: npm test.
import assert from "node:assert/strict";
import { test } from "node:test";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { mockIPC } from "@tauri-apps/api/mocks";
import { parseHTML } from "linkedom";
import { act, createElement } from "react";
import { createServer } from "vite";
import {
  claudeTotal, hasReset, listPrice, modelDetails, modelName, resetText, tokenCount, unmeasuredText, usageAlert,
  usageLevel, windowName,
} from "./usage.ts";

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

const roomModel = (provider, model, overrides) => ({
  provider, model, turns: 1, input_tokens: 100, cached_tokens: 40, output_tokens: 10, cost_usd: 0.1, ...overrides,
});

test("formats token counts and prices without rounding into the next unit", () => {
  assert.deepEqual(
    [0, 999, 1000, 1049, 4739, 9949, 9950, 99_499, 149_773, 999_499, 999_500, 999_950, 1_250_000, 12_345_678, 2e9]
      .map(tokenCount),
    ["0", "999", "1K", "1K", "4.7K", "9.9K", "10K", "99K", "150K", "999K", "1M", "1M", "1.3M", "12M", "2B"],
  );
  assert.deepEqual(
    [null, 0, 0.0004, 0.0099, 0.01, 0.2995, 12.5].map(listPrice),
    ["—", "$0.00", "<$0.01", "<$0.01", "$0.01", "$0.30", "$12.50"],
  );
  assert.deepEqual([null, "claude-opus-5-5", "gemini-3"].map(modelName), ["Default model", "opus-5-5", "gemini-3"]);
});

test("describes a model row, the unmeasured turns and the Claude total", () => {
  const opus = roomModel("claude", "claude-opus-5-5", { turns: 3, input_tokens: 149_773, cached_tokens: 126_802 });
  assert.equal(
    modelDetails(opus),
    "Claude · claude-opus-5-5 · 3 turns\nInput 149,773 (cached 126,802)\nOutput 10",
  );
  assert.match(modelDetails(roomModel("antigravity", null)), /^Antigravity · Default model · 1 turn\n/);

  assert.equal(unmeasuredText([]), null);
  assert.equal(unmeasuredText([{ provider: "codex", turns: 0 }]), null);
  assert.equal(
    unmeasuredText([{ provider: "codex", turns: 2 }, { provider: "claude", turns: 1 }]),
    "Not counted: 2 Codex turns, 1 Claude turn.",
  );

  const haiku = roomModel("claude", "claude-haiku-5-5", { cost_usd: 0.25 });
  const agy = roomModel("antigravity", "gemini", { cost_usd: null });
  assert.equal(claudeTotal([roomModel("claude", "claude-opus-5-5", { cost_usd: 0.5 }), haiku, agy]), 0.75);
  assert.equal(claudeTotal([haiku, agy]), null, "one costed row is not a total");
  assert.equal(claudeTotal([haiku, roomModel("claude", "claude-x", { cost_usd: null }), agy]), null);
  assert.equal(claudeTotal([]), null);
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
  let releaseRoomUsage;
  const replies = {
    claude: read("claude", { status: "signed_out", message: "Sign in required." }),
    antigravity: read("antigravity", { status: "not_installed", message: "Not installed." }),
    codex: read("codex", { plan: "Plus", groups: [{ name: null, note: null, windows: [window5h(100)] }] }),
  };
  const roomUsage = {
    models: [
      roomModel("claude", "claude-opus-5-5", { turns: 3, input_tokens: 149_773, cached_tokens: 126_802, output_tokens: 4739, cost_usd: 0.2995 }),
      roomModel("claude", "claude-haiku-5-5", { input_tokens: 999, cached_tokens: 0, output_tokens: 12, cost_usd: 0.004 }),
      roomModel("antigravity", null, { input_tokens: 1_250_000, cached_tokens: 0, output_tokens: 999_950, cost_usd: null }),
    ],
    unmeasured: [{ provider: "codex", turns: 2 }, { provider: "claude", turns: 1 }],
  };
  let roomReply = new Promise((resolve) => { releaseRoomUsage = () => resolve(roomUsage); });
  mockIPC((_command, { path }) => {
    paths.push(path);
    if (path.startsWith("/rooms/")) {
      const reply = roomReply;
      if (reply instanceof Error) throw reply.message;
      return reply;
    }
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
      code: "r1",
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

    assert.match(section("This room").textContent, /Tokens by model.*Checking…/);
    roomReply = roomUsage;
    releaseRoomUsage();
    await settle();
    const room = section("This room");
    assert.deepEqual([...room.querySelectorAll("thead th")].map((th) => th.textContent), ["Model", "Input", "Output", "List price"]);
    const cells = (row) => [...row.children].map((cell) => cell.textContent);
    assert.deepEqual([...room.querySelectorAll("tbody tr")].map(cells), [
      ["opus-5-5", "150K", "4.7K", "$0.30"],
      ["haiku-5-5", "999", "12", "<$0.01"],
      ["Default model", "1.3M", "1M", "—"],
    ]);
    assert.equal(room.querySelector("tbody tr").getAttribute("title"),
      "Claude · claude-opus-5-5 · 3 turns\nInput 149,773 (cached 126,802)\nOutput 4,739");
    assert.deepEqual(cells(room.querySelector("tfoot tr")), ["Claude total", "$0.30"]);
    const notes = [...room.querySelectorAll(".usage-note")].map((note) => note.textContent);
    assert.deepEqual(notes, [
      "Input includes cached tokens. List price is the API price, not your plan's bill.",
      "Not counted: 2 Codex turns, 1 Claude turn.",
    ]);

    paths.length = 0;
    await act(async () => dialog().querySelector("[aria-label='Refresh usage']").click());
    await settle();
    assert.deepEqual(paths.sort(), [
      "/providers/antigravity/usage?refresh=1",
      "/providers/claude/usage?refresh=1",
      "/providers/codex/usage?refresh=1",
      "/rooms/r1/usage",
    ]);

    roomReply = new Error("Hub is down");
    await act(async () => dialog().querySelector("[aria-label='Refresh usage']").click());
    await settle();
    assert.match(section("This room").textContent, /Could not read room usage: Hub is down/);

    roomReply = { models: [], unmeasured: [] };
    await act(async () => dialog().querySelector("[aria-label='Refresh usage']").click());
    await settle();
    assert.match(section("This room").textContent, /No turns yet\./);
    assert.equal(section("This room").querySelector("table"), null);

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
