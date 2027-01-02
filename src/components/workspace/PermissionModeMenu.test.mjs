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

test("permission menu displays Auto, room-wide Full access, legacy labels, and unsupported reasons", async (t) => {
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
  let grants = 0;
  let revokes = 0;
  const writers = [
    { id: 10, label: "Claude", app: "claude_code" },
    { id: 20, label: "Antigravity", app: "antigravity" },
    { id: 30, label: "Codex", app: "codex" },
  ];
  const baseProps = {
    fullAccessWriters: writers,
    saving: false,
    working: false,
    error: null,
    onSelect: (mode) => selections.push(mode),
    onGrantFullAccess: () => { grants += 1; },
    onRevokeFullAccess: () => { revokes += 1; },
  };
  const trigger = () => document.querySelector('[aria-haspopup="menu"]');
  const options = () => Array.from(document.querySelectorAll('[role="menuitemradio"]'));
  try {
    await act(async () => root.render(createElement(PermissionModeMenu, {
      ...baseProps,
      fullAccessWriters: [],
      value: "auto",
      baseMode: "auto",
    })));
    await act(async () => trigger().click());
    assert.equal(options().length, 2);
    assert.equal(options()[0].getAttribute("aria-checked"), "true");
    assert.equal(options()[0].getAttribute("aria-disabled"), "false");
    assert.equal(options()[0].textContent, "Auto✓Edits run; risky actions are reviewed.");
    assert.equal(options()[1].getAttribute("aria-disabled"), "true");
    assert.match(options()[1].textContent, /No eligible writer is available for Full access/);
    await act(async () => options()[1].click());
    assert.equal(grants, 0);

    await act(async () => root.render(createElement(PermissionModeMenu, { ...baseProps, value: "auto", baseMode: "auto" })));
    // WebKit can blur the focused option without focusing the pressed button.
    await act(async () => options()[1].dispatchEvent(new window.Event("pointerdown", { bubbles: true })));
    await act(async () => options()[0].dispatchEvent(new window.Event("focusout", { bubbles: true })));
    assert.equal(options().length, 2, "The menu must survive until the click");
    await act(async () => options()[1].click());
    assert.equal(options().length, 0, "Clicking Full access opens the confirmation step");
    assert.equal(grants, 0);
    assert.match(document.querySelector(".permission-mode-target").textContent, /Claude, Antigravity, Codex/);
    const enableButton = Array.from(document.querySelectorAll("button")).find((b) => b.textContent === "Enable Full access");
    await act(async () => enableButton.click());
    assert.equal(grants, 1);
    assert.equal(document.querySelector('[role="menu"]'), null);

    // Active Full access shows all eligible writers and revoke button.
    await act(async () => root.render(createElement(PermissionModeMenu, {
      ...baseProps,
      value: "full_access",
      baseMode: "auto",
      fullAccessSession: true,
    })));
    assert.equal(trigger().getAttribute("aria-label"), "Permission mode: Full access");
    await act(async () => trigger().click());
    assert.match(document.querySelector('[role="status"]').textContent, /On for Claude, Antigravity, Codex/);
    assert.doesNotMatch(document.querySelector('[role="menu"]').textContent, /Stops the/);

    // While a Full access turn runs, both ways out say what happens to it.
    await act(async () => root.render(createElement(PermissionModeMenu, {
      ...baseProps,
      value: "full_access",
      fullAccessSession: true,
      fullAccessTurn: true,
    })));
    assert.equal(options()[0].textContent, "AutoStops the current step and continues in Auto.");
    assert.match(document.querySelector('[role="status"]').textContent, /Revoke Full accessStops the running turn\.$/);
    const revokeButton = Array.from(document.querySelectorAll("button")).find((b) => b.textContent === "Revoke Full access");
    await act(async () => revokeButton.click());
    assert.equal(revokes, 1);

    // Legacy room modes show legacy label and switch back to Auto when selected.
    await act(async () => root.render(createElement(PermissionModeMenu, {
      ...baseProps,
      value: null,
      baseMode: null,
    })));
    assert.equal(trigger().getAttribute("aria-label"), "Permission mode: Legacy settings");
    await act(async () => trigger().click());
    assert.match(document.querySelector('[role="note"]').textContent, /Legacy settings stays active until you choose Auto/);
    await act(async () => options()[0].click());
    assert.deepEqual(selections, ["auto"]);
    await act(async () => trigger().click());
    for (const type of ["pointerdown", "focusin"]) {
      await act(async () => document.body.dispatchEvent(new window.Event(type, { bubbles: true })));
      assert.equal(options().length, 0, `Outside ${type} dismisses the menu`);
      if (type === "pointerdown") await act(async () => trigger().click());
    }
  } finally {
    await act(async () => root.unmount());
  }
});

test("Full access confirmation handles eligibility loss and preserves keyboard navigation", async (t) => {
  const { window, document } = setupDom(t);
  let focusedEl = null;
  // eslint-disable-next-line @typescript-eslint/no-this-alias -- the focus stub records the element it was called on.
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
  let grants = 0;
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
    onGrantFullAccess: () => { grants += 1; },
    onRevokeFullAccess: () => {},
  };
  const trigger = () => document.querySelector('[aria-haspopup="menu"]');
  const options = () => Array.from(document.querySelectorAll('[role="menuitemradio"]'));
  try {
    await act(async () => root.render(createElement(PermissionModeMenu, baseProps)));
    await act(async () => trigger().click());
    await act(async () => options()[1].click());

    // Entering confirmation focuses Cancel so keyboard focus is not lost to document.body.
    const cancel = document.querySelector(".permission-mode-cancel");
    assert.ok(focusedEl === cancel, "Entering confirmation must focus Cancel");

    // All writers lose eligibility while confirmation is open.
    await act(async () => root.render(createElement(PermissionModeMenu, {
      ...baseProps,
      fullAccessWriters: [],
    })));
    assert.match(document.querySelector('[role="alert"]').textContent, /No eligible writer is available/);
    const enableButton = Array.from(document.querySelectorAll("button")).find((b) => b.textContent === "Enable Full access");
    assert.equal(enableButton.disabled, true);
    await act(async () => enableButton.click());
    assert.equal(grants, 0);
    await act(async () => cancel.click());
    await act(async () => trigger().click());

    // When Full access is active, Revoke Full access is reachable via menu keyboard navigation.
    await act(async () => root.render(createElement(PermissionModeMenu, {
      ...baseProps,
      value: "full_access",
      fullAccessSession: true,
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

test("for a new room the menu names the folder and says when Full access starts", async (t) => {
  const { document } = setupDom(t);
  const server = await createServer({
    configFile: false,
    optimizeDeps: { noDiscovery: true },
    server: { middlewareMode: true, watch: null, ws: false },
  });
  t.after(() => server.close());
  const { default: PermissionModeMenu } = await server.ssrLoadModule("/src/components/workspace/PermissionModeMenu.tsx");
  const { createRoot } = await import("react-dom/client");
  const root = createRoot(document.getElementById("root"));
  const props = {
    value: "auto", fullAccessWriters: [{ label: "Claude" }], saving: false, working: false, error: null,
    newRoomFolder: "/work/shop", onSelect: () => {},
  };
  const render = (extra) => act(async () => root.render(createElement(PermissionModeMenu, { ...props, ...extra })));
  const trigger = () => document.querySelector('[aria-haspopup="menu"]');
  const confirm = async () => {
    await act(async () => trigger().click());
    await act(async () => document.querySelectorAll('[role="menuitemradio"]')[1].click());
    return document.querySelector(".permission-mode-confirm").textContent;
  };
  try {
    await render();
    const text = await confirm();
    assert.match(text, /Writers: ClaudeFolder: \/work\/shop/);
    assert.match(text, /Starts when the room opens\. Lasts until you revoke it or Strix restarts\./);
    await act(async () => trigger().click());

    await render({ newRoomFolder: null });
    assert.doesNotMatch(await confirm(), /Folder:/);
    await act(async () => trigger().click());

    await render({ newRoomGeneral: true, newRoomFolder: undefined });
    const generalText = await confirm();
    assert.match(generalText, /Room: General chat/);
    assert.doesNotMatch(generalText, /Folder:/);
    assert.match(generalText, /Writers can reach files anywhere on this computer\. Starts when the room opens\./);
    await act(async () => trigger().click());

    await render({ value: "full_access", newRoomGeneral: true, newRoomFolder: undefined });
    await act(async () => trigger().click());
    assert.equal(document.querySelector('[role="status"]').textContent, "Starts for Claude when the room opens.");
    await act(async () => trigger().click());

    await render({ value: "full_access", newRoomGeneral: false, newRoomFolder: "/work/shop" });
    await act(async () => trigger().click());
    assert.equal(document.querySelector('[role="status"]').textContent, "Starts for Claude when the room opens.");

    await render({ disabled: true });
    assert.equal(trigger().getAttribute("aria-disabled"), "true");
    assert.equal(document.querySelector('[role="menu"]'), null);
  } finally {
    await act(async () => root.unmount());
  }
});

test("the keyboard opens the menu, moves through it and backs out one step at a time", async (t) => {
  const { window, document } = setupDom(t);
  let focusedEl = null;
  // eslint-disable-next-line @typescript-eslint/no-this-alias -- the focus stub records the element it was called on.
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
  const selections = [];
  const props = {
    value: "auto", fullAccessWriters: [{ label: "Claude" }], saving: false, working: false, error: null,
    onSelect: (mode) => selections.push(mode),
  };
  const render = (extra) => act(async () => root.render(createElement(PermissionModeMenu, { ...props, ...extra })));
  const trigger = () => document.querySelector('[aria-haspopup="menu"]');
  const menu = () => document.querySelector('[role="menu"]');
  const options = () => Array.from(document.querySelectorAll('[role="menuitemradio"]'));
  const press = async (target, key) => {
    const event = Object.assign(new window.Event("keydown", { bubbles: true, cancelable: true }), { key });
    await act(async () => target.dispatchEvent(event));
    return event;
  };
  try {
    await render({ saving: true });
    assert.equal(trigger().textContent, "Saving…");
    assert.equal(trigger().getAttribute("data-mode"), "auto");
    assert.equal(trigger().getAttribute("aria-disabled"), "true");
    await act(async () => trigger().click());
    assert.equal((await press(trigger(), "ArrowDown")).defaultPrevented, false);
    assert.equal(menu(), null);

    await render();
    assert.equal((await press(trigger(), "ArrowDown")).defaultPrevented, true);
    assert.ok(focusedEl === options()[0], "the checked option takes focus");

    for (const [from, key, to] of [[0, "ArrowDown", 1], [1, "ArrowDown", 0], [0, "ArrowUp", 1], [1, "Home", 0], [0, "End", 1]]) {
      assert.equal((await press(options()[from], key)).defaultPrevented, true);
      assert.ok(focusedEl === options()[to], `${key} from ${from}`);
    }
    focusedEl = null;
    assert.equal((await press(options()[0], "a")).defaultPrevented, false);
    assert.equal(focusedEl, null);

    // In the confirmation arrows are left alone, and Escape goes back to the options first.
    await act(async () => options()[1].click());
    const cancel = document.querySelector(".permission-mode-cancel");
    assert.equal((await press(cancel, "ArrowDown")).defaultPrevented, false);
    assert.match(menu().textContent, /Lasts until you revoke it or Strix restarts\. Revoking stops running Full access turns\./);
    assert.doesNotMatch(menu().textContent, /Folder:/);
    assert.equal((await press(cancel, "Escape")).defaultPrevented, true);
    assert.equal(options().length, 2);
    await press(menu(), "Escape");
    assert.equal(menu(), null);
    assert.ok(focusedEl === trigger());

    // Choosing the current mode only closes the menu.
    await act(async () => trigger().click());
    await act(async () => options()[0].click());
    assert.equal(menu(), null);
    assert.deepEqual(selections, []);

    // Active Full access: choosing it again closes, and without a revoke action there is no button.
    await render({ value: "full_access", fullAccessWriters: [] });
    await act(async () => trigger().click());
    assert.equal(document.querySelector('[role="status"]').textContent, "On for all writers until revoke or restart.");
    assert.equal(document.querySelector('[role="menuitem"]'), null);
    assert.equal(options()[1].getAttribute("aria-disabled"), "false");
    await act(async () => options()[1].click());
    assert.equal(menu(), null);
    assert.equal(document.querySelector(".permission-mode-confirm"), null);

    // Reopening after an outside click starts at the options, not at the confirmation.
    await render();
    await act(async () => trigger().click());
    await act(async () => options()[1].click());
    await act(async () => document.body.dispatchEvent(new window.Event("pointerdown", { bubbles: true })));
    await act(async () => trigger().click());
    assert.equal(options().length, 2);
    await act(async () => trigger().click());
    assert.equal(menu(), null);
  } finally {
    await act(async () => root.unmount());
  }
});
