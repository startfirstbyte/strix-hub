import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { THEMES, applyTheme, savedTheme } from "./theme.ts";

const css = readFileSync(new URL("../styles/base.css", import.meta.url), "utf8");

function themeVariables(id) {
  // Anchored to a line start so the shared dark selector list does not match.
  const block = css.match(new RegExp(`^:root\\[data-theme="${id}"\\] \\{([^}]*)\\}`, "m"));
  assert.ok(block, `base.css has no block for ${id}`);
  return Object.fromEntries([...block[1].matchAll(/--([\w-]+):\s*([^;]+);/g)].map(([, name, value]) => [name, value.trim()]));
}

function withGlobals(t, storage) {
  const attributes = new Map();
  const documentElement = {
    dataset: new Proxy({}, { set: (_, key, value) => { attributes.set(`data-${key}`, value); return true; } }),
    removeAttribute: name => attributes.delete(name),
  };
  for (const [name, value] of Object.entries({ document: { documentElement }, localStorage: storage })) {
    const descriptor = Object.getOwnPropertyDescriptor(globalThis, name);
    Object.defineProperty(globalThis, name, { configurable: true, writable: true, value });
    t.after(() => descriptor ? Object.defineProperty(globalThis, name, descriptor) : delete globalThis[name]);
  }
  return attributes;
}

test("every chosen theme has a base.css palette whose colors match its menu swatch", () => {
  for (const theme of THEMES.filter(option => option.id !== "auto")) {
    const vars = themeVariables(theme.id);
    assert.deepEqual(theme.swatch, [vars.ground, vars.surface, vars.accent], theme.id);
    for (const name of ["sunk", "line", "ink", "ink-2", "muted", "on-accent", "accent-soft"]) {
      assert.ok(vars[name], `${theme.id} sets --${name}`);
    }
  }
});

test("dark themes share the dark status colors, shadow and color scheme", () => {
  const dark = THEMES.filter(option => !["auto", "light"].includes(option.id)).map(option => `:root[data-theme="${option.id}"]`);
  const shared = css.match(/((?::root\[data-theme="\w+"\],?\s*)+)\{([^}]*color-scheme: dark;[^}]*)\}/);
  assert.ok(shared, "base.css has a shared dark block");
  assert.deepEqual(shared[1].split(",").map(selector => selector.trim()).filter(Boolean).sort(), dark.sort());
  assert.match(shared[2], /--shadow:/);
});

test("a saved theme is restored, an unknown or unreadable one falls back to Auto", (t) => {
  const storage = new Map();
  const attributes = withGlobals(t, { getItem: key => storage.get(key) ?? null, setItem: (key, value) => storage.set(key, value) });
  applyTheme("forest");
  assert.equal(attributes.get("data-theme"), "forest");
  assert.equal(savedTheme(), "forest");
  applyTheme("auto");
  assert.equal(attributes.has("data-theme"), false);
  assert.equal(savedTheme(), "auto");
  storage.set("strix.theme", "solarized");
  assert.equal(savedTheme(), "auto");
  globalThis.localStorage = { getItem() { throw new Error("blocked"); }, setItem() { throw new Error("blocked"); } };
  assert.equal(savedTheme(), "auto");
  assert.doesNotThrow(() => applyTheme("plum"));
  assert.equal(attributes.get("data-theme"), "plum");
});
