import assert from "node:assert/strict";
import test from "node:test";
import { parseHTML } from "linkedom";
import { act, createElement } from "react";
import { createServer } from "vite";

function setupDom(t) {
  const { window, document } = parseHTML("<html><body><div id='root'></div></body></html>");
  for (const [name, value] of Object.entries({ window, document, IS_REACT_ACT_ENVIRONMENT: true })) {
    const descriptor = Object.getOwnPropertyDescriptor(globalThis, name);
    Object.defineProperty(globalThis, name, { configurable: true, writable: true, value });
    t.after(() => {
      if (descriptor) Object.defineProperty(globalThis, name, descriptor);
      else delete globalThis[name];
    });
  }
  return { window, document };
}

test("permission menu displays Plan, Auto, Full access, legacy labels, and unsupported reasons", async (t) => {
  const { window, document } = setupDom(t);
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
  const grants = [];
  let revokes = 0;
  const writers = [
    { id: 10, label: "Claude", app: "claude_code" },
    { id: 20, label: "Codex", app: "codex" },
  ];
  const baseProps = {
    limits: { plan: ["Antigravity Plan requires Windows."] },
    notices: { auto: ["Claude Code uses Manual if Auto is unavailable."] },
    fullAccessWriters: writers,
    saving: false,
    working: false,
    error: null,
    onSelect: (mode) => selections.push(mode),
    onGrantFullAccess: (memberId) => grants.push(memberId),
    onRevokeFullAccess: () => { revokes += 1; },
  };
  const trigger = () => document.querySelector('[aria-haspopup="menu"]');
  const options = () => Array.from(document.querySelectorAll('[role="menuitemradio"]'));
  try {
    await act(async () => root.render(createElement(PermissionModeMenu, { ...baseProps, value: "auto", baseMode: "auto" })));
    await act(async () => trigger().click());
    assert.equal(options().length, 3);
    assert.equal(options()[0].getAttribute("aria-disabled"), "true");
    assert.match(options()[0].textContent, /Antigravity Plan requires Windows/);
    assert.equal(options()[1].getAttribute("aria-checked"), "true");
    assert.equal(options()[1].getAttribute("aria-disabled"), "false");
    assert.match(options()[1].textContent, /Claude Code uses Manual/);
    await act(async () => options()[0].click());
    assert.deepEqual(selections, []);

    // WebKit can blur the focused option without focusing the pressed button.
    await act(async () => options()[2].dispatchEvent(new window.Event("pointerdown", { bubbles: true })));
    await act(async () => options()[1].dispatchEvent(new window.Event("focusout", { bubbles: true })));
    assert.equal(options().length, 3, "The menu must survive until the click");
    await act(async () => options()[2].click());
    assert.equal(options().length, 0, "Clicking Full access opens the confirmation step");
    assert.deepEqual(grants, []);
    const select = document.querySelector("select");
    assert.ok(select);
    const selectOptions = Array.from(select.querySelectorAll("option"));
    selectOptions[0].selected = false;
    selectOptions[1].selected = true;
    await act(async () => select.dispatchEvent(new window.Event("change", { bubbles: true })));
    const enableButton = Array.from(document.querySelectorAll("button")).find((b) => b.textContent === "Enable Full access");
    await act(async () => enableButton.click());
    assert.deepEqual(grants, [20]);
    assert.equal(document.querySelector('[role="menu"]'), null);

    // Active Full access shows grant status and revoke button.
    await act(async () => root.render(createElement(PermissionModeMenu, {
      ...baseProps,
      value: "full_access",
      baseMode: "auto",
      fullAccessSession: true,
      fullAccessMember: writers[1],
    })));
    assert.equal(trigger().getAttribute("aria-label"), "Permission mode: Full access · Codex");
    await act(async () => trigger().click());
    assert.match(document.querySelector('[role="status"]').textContent, /Active for Codex/);
    const revokeButton = Array.from(document.querySelectorAll("button")).find((b) => b.textContent === "Revoke Full access");
    await act(async () => revokeButton.click());
    assert.equal(revokes, 1);

    // Plan mode disables Full access until switching to Auto.
    await act(async () => root.render(createElement(PermissionModeMenu, {
      ...baseProps,
      limits: {},
      value: "plan",
      baseMode: "plan",
    })));
    assert.equal(trigger().getAttribute("aria-label"), "Permission mode: Plan");
    await act(async () => trigger().click());
    assert.equal(options()[2].getAttribute("aria-disabled"), "true");
    assert.match(options()[2].textContent, /Switch to Auto before enabling Full access/);
    await act(async () => options()[1].click());
    assert.deepEqual(selections, ["auto"]);

    // Legacy room modes show legacy label and stay read-only until switched.
    await act(async () => root.render(createElement(PermissionModeMenu, {
      ...baseProps,
      limits: {},
      value: "manual",
      baseMode: "manual",
    })));
    assert.equal(trigger().getAttribute("aria-label"), "Permission mode: Manual (legacy)");
    await act(async () => trigger().click());
    assert.match(document.querySelector('[role="note"]').textContent, /Manual \(legacy\) stays active/);
    for (const type of ["pointerdown", "focusin"]) {
      await act(async () => document.body.dispatchEvent(new window.Event(type, { bubbles: true })));
      assert.equal(options().length, 0, `Outside ${type} dismisses the menu`);
      if (type === "pointerdown") await act(async () => trigger().click());
    }
  } finally {
    await act(async () => root.unmount());
  }
});

test("Full access confirmation blocks silent writer retargeting and preserves keyboard navigation", async (t) => {
  const { window, document } = setupDom(t);
  let focusedEl = null;
  window.HTMLElement.prototype.focus = function focus() { focusedEl = this; };
  const server = await createServer({
    configFile: false,
    optimizeDeps: { noDiscovery: true },
    server: { middlewareMode: true, watch: null, ws: false },
  });
  t.after(() => server.close());
  const { default: PermissionModeMenu } = await server.ssrLoadModule("/src/components/workspace/PermissionModeMenu.tsx");
  const { createRoot } = await import("react-dom/client");
  const root = createRoot(document.getElementById("root"));
  const grants = [];
  const writers = [
    { id: 10, label: "Claude", app: "claude_code" },
    { id: 20, label: "Codex", app: "codex" },
  ];
  const baseProps = {
    value: "auto",
    baseMode: "auto",
    fullAccessWriters: writers,
    saving: false,
    working: false,
    error: null,
    onSelect: () => {},
    onGrantFullAccess: (memberId) => grants.push(memberId),
    onRevokeFullAccess: () => {},
  };
  const trigger = () => document.querySelector('[aria-haspopup="menu"]');
  const options = () => Array.from(document.querySelectorAll('[role="menuitemradio"]'));
  try {
    await act(async () => root.render(createElement(PermissionModeMenu, baseProps)));
    await act(async () => trigger().click());
    await act(async () => options()[2].click());

    // Entering confirmation focuses the writer selector (not lost to document.body).
    const select = document.querySelector(".permission-mode-select");
    assert.ok(focusedEl === select, "Entering confirmation must focus the writer selector");

    // Selected writer (10: Claude) loses eligibility while confirmation is open.
    await act(async () => root.render(createElement(PermissionModeMenu, {
      ...baseProps,
      fullAccessWriters: [writers[1]],
    })));
    assert.match(document.querySelector('[role="alert"]').textContent, /no longer eligible/);
    const enableButton = Array.from(document.querySelectorAll("button")).find((b) => b.textContent === "Enable Full access");
    assert.equal(enableButton.disabled, true);
    await act(async () => enableButton.click());
    assert.deepEqual(grants, [], "Must never silently grant Full access to a different writer");

    // Explicitly selecting the remaining writer re-enables confirmation.
    const nextSelect = document.querySelector(".permission-mode-select");
    const selectOptions = Array.from(nextSelect.querySelectorAll("option"));
    selectOptions[0].selected = false;
    selectOptions[1].selected = true;
    await act(async () => nextSelect.dispatchEvent(new window.Event("change", { bubbles: true })));
    assert.equal(enableButton.disabled, false);
    await act(async () => enableButton.click());
    assert.deepEqual(grants, [20]);

    // When Full access is active, Revoke Full access is reachable via menu keyboard navigation.
    await act(async () => root.render(createElement(PermissionModeMenu, {
      ...baseProps,
      value: "full_access",
      fullAccessSession: true,
      fullAccessMember: writers[1],
    })));
    await act(async () => trigger().click());
    const menu = document.querySelector('[role="menu"]');
    const revoke = document.querySelector('[role="menuitem"]');
    assert.equal(revoke.textContent, "Revoke Full access");
    const homeEvent = Object.assign(new window.Event("keydown", { bubbles: true, cancelable: true }), { key: "Home" });
    await act(async () => menu.dispatchEvent(homeEvent));
    assert.ok(focusedEl === revoke, "Home key in menu must focus Revoke Full access");
  } finally {
    await act(async () => root.unmount());
  }
});
