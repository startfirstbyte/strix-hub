import assert from "node:assert/strict";
import { readdirSync, readFileSync } from "node:fs";
import { test } from "node:test";
import { THEMES, applyTheme, savedTheme } from "./theme.ts";

const css = readFileSync(new URL("../styles/base.css", import.meta.url), "utf8");

const darkThemes = THEMES.filter(option => !["auto", "light"].includes(option.id)).map(option => option.id);

function ruleVariables(pattern, label) {
  const block = css.match(pattern);
  assert.ok(block, `base.css has no ${label} block`);
  return Object.fromEntries([...block[1].matchAll(/--([\w-]+):\s*([^;]+);/g)].map(([, name, value]) => [name, value.trim()]));
}

function themeVariables(id) {
  // Anchored to a line start so the shared dark selector list does not match.
  return ruleVariables(new RegExp(`^:root\\[data-theme="${id}"\\] \\{([^}]*)\\}`, "m"), id);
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
  const dark = darkThemes.map(id => `:root[data-theme="${id}"]`);
  const shared = css.match(/((?::root\[data-theme="\w+"\],?\s*)+)\{([^}]*color-scheme: dark;[^}]*)\}/);
  assert.ok(shared, "base.css has a shared dark block");
  assert.deepEqual(shared[1].split(",").map(selector => selector.trim()).filter(Boolean).sort(), dark.sort());
  assert.match(shared[2], /--shadow:/);
});

const sharedDarkVariables = () => ruleVariables(/(?::root\[data-theme="\w+"\],?\s*){2,}\{([^}]*)\}/, "shared dark");

/** The variables a chosen theme ends up with: a dark theme's own block over the shared dark one. */
function resolvedVariables(id) {
  return id === "light" ? themeVariables(id) : { ...sharedDarkVariables(), ...themeVariables(id) };
}

function hexColor(vars, name) {
  const reference = vars[name]?.match(/^var\(--([\w-]+)\)$/);
  if (reference) return hexColor(vars, reference[1]);
  assert.match(vars[name] ?? "", /^#[0-9a-f]{6}$/i, `--${name} is a hex color`);
  return vars[name];
}

/** WCAG 2 contrast ratio of two #rrggbb colors. */
function contrast(first, second) {
  const luminance = hex => [[1, 0.2126], [3, 0.7152], [5, 0.0722]].reduce((sum, [start, weight]) => {
    const channel = parseInt(hex.slice(start, start + 2), 16) / 255;
    return sum + weight * (channel <= 0.04045 ? channel / 12.92 : ((channel + 0.055) / 1.055) ** 2.4);
  }, 0);
  const [light, dark] = [luminance(first), luminance(second)].sort((a, b) => b - a);
  return (light + 0.05) / (dark + 0.05);
}

test("the system color scheme defaults repeat the chosen Morning Mist and Night Mist colors", () => {
  const lightDefault = ruleVariables(/^:root \{([^}]*)\}/m, "light default");
  const darkDefault = ruleVariables(/@media \(prefers-color-scheme: dark\) \{\s*:root \{([^}]*)\}/, "dark default");
  assert.deepEqual(lightDefault, themeVariables("light"));
  assert.deepEqual(darkDefault, resolvedVariables("night"));
});

test("every theme defines the Codex color and the control boundary color", () => {
  for (const id of ["light", ...darkThemes]) {
    const vars = resolvedVariables(id);
    assert.ok(vars.codex, `${id} sets --codex`);
    assert.ok(vars["line-strong"], `${id} sets --line-strong`);
  }
});

test("every theme keeps muted text, the Codex color and control boundaries readable", () => {
  const surfaces = ["ground", "surface", "sunk"];
  const requirements = [
    { color: "muted", backgrounds: ["accent-soft"], minimum: 4.5 },
    { color: "codex", backgrounds: [...surfaces, "accent-soft"], minimum: 4.5 },
    { color: "line-strong", backgrounds: surfaces, minimum: 3 },
  ];
  const failures = [];
  for (const id of ["light", ...darkThemes]) {
    const vars = resolvedVariables(id);
    for (const { color, backgrounds, minimum } of requirements) {
      for (const background of backgrounds) {
        const ratio = contrast(hexColor(vars, color), hexColor(vars, background));
        if (ratio < minimum) failures.push(`${id}: --${color} on --${background} is ${ratio.toFixed(2)}, needs ${minimum}`);
      }
    }
  }
  assert.deepEqual(failures, []);
});

test("every theme keeps decorative lines quieter than control boundaries", () => {
  for (const id of ["light", ...darkThemes]) {
    const vars = resolvedVariables(id);
    const surface = hexColor(vars, "surface");
    const decorative = contrast(hexColor(vars, "line"), surface);
    const boundary = contrast(hexColor(vars, "line-strong"), surface);
    assert.ok(decorative < boundary, `${id}: --line is ${decorative.toFixed(2)}, --line-strong is ${boundary.toFixed(2)}`);
    assert.ok(decorative < 2, `${id}: --line is ${decorative.toFixed(2)} on --surface, needs less than 2`);
  }
});

test("every box-shadow takes its color from a theme token", () => {
  const styles = new URL("../styles/", import.meta.url);
  const failures = [];
  for (const file of readdirSync(styles).filter(name => name.endsWith(".css"))) {
    const source = readFileSync(new URL(file, styles), "utf8").replace(/\/\*[\s\S]*?\*\//g, "");
    for (const [, value] of source.matchAll(/box-shadow:\s*([^;}]+)/g)) {
      if (/#[0-9a-f]{3,8}\b|\brgba?\(/i.test(value)) failures.push(`${file}: ${value.trim()}`);
    }
  }
  assert.deepEqual(failures, []);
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
