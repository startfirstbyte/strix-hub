import assert from "node:assert/strict";
import { after, before, test } from "node:test";
import { parseHTML } from "linkedom";
import { act, createElement } from "react";
import { createServer } from "vite";

const { window, document } = parseHTML("<html><body><div id='root'></div></body></html>");
document.oninput = null;
const globals = { window, document, IS_REACT_ACT_ENVIRONMENT: true };
const previous = new Map();
let server, ModelEffortControls, createRoot;

before(async () => {
  for (const [name, value] of Object.entries(globals)) {
    previous.set(name, Object.getOwnPropertyDescriptor(globalThis, name));
    Object.defineProperty(globalThis, name, { configurable: true, writable: true, value });
  }
  server = await createServer({
    configFile: false,
    optimizeDeps: { noDiscovery: true },
    server: { middlewareMode: true, watch: null, ws: false },
  });
  ({ default: ModelEffortControls } = await server.ssrLoadModule("/src/components/inspector/ModelEffortControls.tsx"));
  ({ createRoot } = await import("react-dom/client"));
});

after(async () => {
  await server?.close();
  for (const [name, descriptor] of previous) {
    if (descriptor) Object.defineProperty(globalThis, name, descriptor);
    else delete globalThis[name];
  }
});

/** The controls under test, with the calls they make. `update` rerenders with new props. */
async function mount(t, initial = {}) {
  const changes = [];
  const refreshes = [];
  let props = {
    provider: "claude",
    model: null,
    effort: null,
    cli: { provider: "claude", path: "/bin/claude", models: ["opus", "sonnet"] },
    refreshing: false,
    disabled: false,
    onRefresh: () => refreshes.push(true),
    onChange: (model, effort) => changes.push([model, effort]),
    ...initial,
  };
  const root = createRoot(document.getElementById("root"));
  t.after(() => act(async () => root.unmount()));
  const update = async (next = {}) => {
    props = { ...props, ...next };
    await act(async () => root.render(createElement(ModelEffortControls, props)));
  };
  await update();
  return { changes, refreshes, update };
}

const $ = (selector) => document.querySelector(selector);
const all = (selector) => Array.from(document.querySelectorAll(selector));
const modelSelect = () => $("#root select:not(.prov-effort select)");
const modelInput = () => $("#root input");
const effortSelect = () => $(".prov-effort select");
const optionLabels = (select) => Array.from(select.querySelectorAll("option"), (option) => option.textContent);
const shownOption = (select) => select.querySelector("option[selected]")?.textContent;
const efforts = () => all('[role="group"][aria-label="Effort"] button');
const effortLabels = () => efforts().map((button) => button.textContent);
const pressed = () => efforts().filter((button) => button.getAttribute("aria-pressed") === "true").map((b) => b.textContent);
const byText = (text) => all("button").find((button) => button.textContent === text);
const refresh = () => $('button[aria-label="Refresh models"]');
const dispatch = (element, type, init = {}) =>
  act(async () => {
    element.dispatchEvent(Object.assign(new window.Event(type, { bubbles: true, cancelable: true }), init));
  });
const click = (element) => dispatch(element, "click");

/** Pick an option by its text. linkedom has neither a settable select value nor selectedOptions. */
async function choose(select, label) {
  const option = Array.from(select.querySelectorAll("option")).find((item) => item.textContent === label);
  assert.ok(option, `no option ${label}`);
  const value = option.getAttribute("value") ?? option.textContent;
  Object.defineProperty(select, "value", { configurable: true, get: () => value });
  Object.defineProperty(select, "selectedOptions", { configurable: true, get: () => [option] });
  await dispatch(select, "change");
}

async function type(input, value) {
  if (!input.type) input.type = "text";
  Object.getOwnPropertyDescriptor(Object.getPrototypeOf(input), "value").set.call(input, value);
  await dispatch(input, "input");
}

const cliWith = (models, extra = {}) => ({ provider: "claude", path: "/bin/claude", models, ...extra });
const families = [
  "gemini-4-neon-high",
  "gemini-4-neon-low",
  "gemini-4-neon-medium",
  "gemini-4-pro-low",
  "gemini-4-pro-max",
  "gemini-4-flat",
];
const agy = (extra = {}) => ({ provider: "antigravity", cli: cliWith(families), ...extra });

test("the full layout labels the model select, lists Default first and lays out a grid", async (t) => {
  const view = await mount(t);

  const grid = $("#root > div");
  assert.equal(grid.className, "");
  assert.match(grid.getAttribute("style"), /grid-template-columns:\s*64px minmax\(0, 1fr\)/);
  const select = modelSelect();
  assert.equal(select.getAttribute("class"), "field grow");
  assert.match(select.getAttribute("style"), /padding:\s*6px 10px/);
  assert.equal(select.getAttribute("aria-label"), null);
  assert.equal($("#root label").textContent, "Model");
  assert.equal($("#root label").getAttribute("for"), select.id);
  assert.deepEqual(optionLabels(select), ["Default", "opus", "sonnet"]);
  assert.equal(shownOption(select), "Default");
  assert.deepEqual(effortLabels(), ["Default", "Low", "Med", "High", "XHigh", "Max"]);
  assert.deepEqual(pressed(), ["Default"]);
  assert.equal(refresh().getAttribute("class"), "btn icon-btn");
  assert.equal(refresh().getAttribute("title"), "Refresh models");

  await view.update({ labelWidth: 96 });
  assert.match($("#root > div").getAttribute("style"), /grid-template-columns:\s*96px minmax\(0, 1fr\)/);
});

test("the compact layout is one row with an Effort select and no visible model label", async (t) => {
  await mount(t, { compact: true });

  assert.equal($("#root > div").getAttribute("class"), "prov-selects");
  const select = modelSelect();
  assert.equal(select.getAttribute("class"), "field field-sm grow");
  assert.equal(select.getAttribute("style"), null);
  assert.equal(select.getAttribute("aria-label"), "Model");
  assert.deepEqual(optionLabels(select), ["Default model", "opus", "sonnet"]);
  assert.equal($(".prov-effort > span").textContent, "Effort");
  assert.equal(effortSelect().getAttribute("class"), "field field-sm");
  assert.deepEqual(optionLabels(effortSelect()), ["Default", "Low", "Med", "High", "XHigh", "Max"]);
  assert.equal(shownOption(effortSelect()), "Default");
  assert.equal(refresh().getAttribute("class"), "btn icon-btn-sm");
  assert.equal(efforts().length, 0);
});

test("the CLI's defaults are named in the Default entries", async (t) => {
  const view = await mount(t, { cli: cliWith(["opus"], { default_model: "opus-5", default_effort: "medium" }) });

  assert.equal(optionLabels(modelSelect())[0], "opus-5 (default)");
  assert.equal(effortLabels()[0], "Default (Med)");

  await view.update({ cli: cliWith(["opus"], { default_effort: "ultra" }), compact: true });
  assert.equal(optionLabels(effortSelect())[0], "Default (ultra)");

  await view.update({ cli: undefined });
  assert.deepEqual(optionLabels(modelSelect()), ["Default model"]);
  assert.equal(optionLabels(effortSelect())[0], "Default");
});

test("each provider offers its own effort levels when the model name carries none", async (t) => {
  const view = await mount(t, { provider: "codex", cli: cliWith(["gpt-6.2-sol"]) });
  assert.deepEqual(effortLabels(), ["Default", "Low", "Med", "High", "XHigh"]);

  await view.update({ provider: "antigravity", cli: cliWith(["gemini-4-flat"]) });
  assert.deepEqual(effortLabels(), ["Default", "Low", "Med", "High", "XHigh", "Max"]);
});

test("without effort in the name, picking a model or level keeps the other one", async (t) => {
  const view = await mount(t, { model: "opus", effort: "high" });
  assert.equal(shownOption(modelSelect()), "opus");
  assert.deepEqual(pressed(), ["High"]);

  await choose(modelSelect(), "sonnet");
  await choose(modelSelect(), "Default");
  await click(byText("Low"));
  await click(byText("Default"));
  await click(byText("High"));

  assert.deepEqual(view.changes, [
    ["sonnet", "high"],
    [null, "high"],
    ["opus", "low"],
    ["opus", null],
    ["opus", "high"],
  ]);
});

test("the compact Effort select changes the level and sends null for Default", async (t) => {
  const view = await mount(t, { compact: true, model: "opus", effort: "max" });
  assert.equal(shownOption(effortSelect()), "Max");

  await choose(effortSelect(), "Low");
  await choose(effortSelect(), "Default");

  assert.deepEqual(view.changes, [["opus", "low"], ["opus", null]]);
});

test("a model the CLI does not list stays selectable as its own option", async (t) => {
  const view = await mount(t, { model: "my-model" });
  assert.deepEqual(optionLabels(modelSelect()), ["Default", "opus", "sonnet", "my-model"]);
  assert.equal(shownOption(modelSelect()), "my-model");

  await view.update({ model: "my-model-high" });
  assert.deepEqual(optionLabels(modelSelect()), ["Default", "opus", "sonnet", "my-model-high"]);
  assert.deepEqual(effortLabels(), ["Default", "Low", "Med", "High", "XHigh", "Max"]);
});

test("claude keeps a listed model named default", async (t) => {
  await mount(t, { cli: cliWith(["default", "opus"]) });
  assert.deepEqual(optionLabels(modelSelect()), ["Default", "default", "opus"]);
});

test("models with effort in the name are listed once per line, with that line's levels in order", async (t) => {
  const view = await mount(t, agy({ model: "gemini-4-neon-medium" }));

  assert.deepEqual(optionLabels(modelSelect()), ["Default", "gemini-4-neon", "gemini-4-pro", "gemini-4-flat"]);
  assert.equal(shownOption(modelSelect()), "gemini-4-neon");
  assert.deepEqual(effortLabels(), ["Low", "Med", "High"]);
  assert.deepEqual(pressed(), ["Med"]);

  await click(byText("High"));
  await view.update({ model: "gemini-4-pro-max" });
  assert.deepEqual(effortLabels(), ["Low", "Max"]);
  assert.deepEqual(pressed(), ["Max"]);

  assert.deepEqual(view.changes, [["gemini-4-neon-high", null]]);
});

test("picking another line keeps the level, else takes High, else the first level", async (t) => {
  const view = await mount(t, agy({ model: "gemini-4-neon-low" }));
  await choose(modelSelect(), "gemini-4-pro"); // has low

  await view.update({ model: "gemini-4-pro-max" });
  await choose(modelSelect(), "gemini-4-neon"); // no max: high

  await view.update({ model: "gemini-4-neon-medium" });
  await choose(modelSelect(), "gemini-4-pro"); // no medium and no high: first

  await view.update({ model: "gemini-4-flat", effort: "medium" });
  await choose(modelSelect(), "gemini-4-neon"); // level from the separate effort

  await view.update({ model: null, effort: null });
  await choose(modelSelect(), "gemini-4-neon"); // nothing wanted: high

  await view.update({ model: "gemini-4-neon-low", effort: "high" });
  await choose(modelSelect(), "gemini-4-flat"); // no levels: keeps effort
  await choose(modelSelect(), "Default");

  assert.deepEqual(view.changes, [
    ["gemini-4-pro-low", null],
    ["gemini-4-neon-high", null],
    ["gemini-4-pro-low", null],
    ["gemini-4-neon-medium", null],
    ["gemini-4-neon-high", null],
    ["gemini-4-flat", "high"],
    [null, "high"],
  ]);
});

test("a line set without a level asks to choose one", async (t) => {
  const view = await mount(t, agy({ model: "gemini-4-neon", effort: "high", compact: true }));

  assert.equal(shownOption(modelSelect()), "gemini-4-neon");
  assert.deepEqual(optionLabels(effortSelect()), ["Choose", "Low", "Med", "High"]);
  assert.equal(shownOption(effortSelect()), "Choose");
  await choose(effortSelect(), "Low");

  await view.update({ compact: false });
  assert.deepEqual(effortLabels(), ["Low", "Med", "High"]);
  assert.deepEqual(pressed(), []);
  await click(byText("Med"));

  assert.deepEqual(view.changes, [["gemini-4-neon-low", null], ["gemini-4-neon-medium", null]]);
});

test("a level that the line does not have is treated as part of the model name", async (t) => {
  await mount(t, agy({ model: "gemini-4-neon-max", effort: "low" }));

  assert.equal(shownOption(modelSelect()), "gemini-4-neon-max");
  assert.deepEqual(effortLabels(), ["Default", "Low", "Med", "High", "XHigh", "Max"]);
  assert.deepEqual(pressed(), ["Low"]);
});

test("codex hides the CLI's default entry, keeps suffixes in names and offers Custom", async (t) => {
  const view = await mount(t, {
    provider: "codex",
    cli: cliWith(["default", "gpt-6-codex-max", "gpt-6-sol"]),
    model: "gpt-6-codex-max",
  });

  assert.deepEqual(optionLabels(modelSelect()), ["Default (Codex CLI)", "gpt-6-codex-max", "gpt-6-sol", "Custom…"]);
  assert.equal(shownOption(modelSelect()), "gpt-6-codex-max");
  assert.deepEqual(effortLabels(), ["Default", "Low", "Med", "High", "XHigh"]);
  assert.equal(byText("List"), undefined);

  await choose(modelSelect(), "gpt-6-sol");
  await choose(modelSelect(), "Custom…");

  assert.deepEqual(view.changes, [["gpt-6-sol", null]]);
  assert.equal(modelSelect(), null);
  assert.equal(modelInput().getAttribute("placeholder"), "Default (Codex CLI)");
  assert.equal(modelInput().getAttribute("class"), "field grow");
  assert.equal(modelInput().getAttribute("aria-label"), null);
  assert.equal(modelInput().id, $("#root label").getAttribute("for"));
  assert.equal(byText("List").getAttribute("class"), "btn");

  await click(byText("List"));
  assert.equal(modelInput(), null);
  assert.equal(shownOption(modelSelect()), "gpt-6-codex-max");
});

test("codex without a model list takes the model as text and sends every change", async (t) => {
  const view = await mount(t, { provider: "codex", cli: cliWith(["default"]), effort: "low", compact: true });

  assert.equal(modelInput().getAttribute("aria-label"), "Model");
  assert.equal(modelInput().getAttribute("class"), "field field-sm grow");
  assert.equal(modelInput().getAttribute("style"), null);
  assert.equal(modelInput().getAttribute("placeholder"), "Default model");
  assert.equal(byText("List"), undefined);

  await type(modelInput(), "gpt-7");
  await view.update({ model: "gpt-7" });
  await type(modelInput(), "");
  await dispatch(modelInput(), "focusout");

  assert.deepEqual(view.changes, [["gpt-7", "low"], [null, "low"]]);
});

test("with commit on blur the typed model is sent once, trimmed, when the field is left", async (t) => {
  const view = await mount(t, { provider: "codex", cli: cliWith([]), model: "gpt-6", effort: "high", commitModelOnBlur: true });
  const input = modelInput();

  await dispatch(input, "focusout");
  await type(input, "  gpt-7  ");
  assert.deepEqual(view.changes, []);
  assert.equal(input.value, "  gpt-7  ");
  await dispatch(input, "focusout");
  assert.deepEqual(view.changes, [["gpt-7", "high"]]);
  assert.equal(input.value, "gpt-6", "the draft is dropped, so the field shows the model again");

  await type(input, "gpt-6 ");
  await dispatch(input, "focusout");
  assert.equal(view.changes.length, 1, "an unchanged model is not sent");

  await type(input, "   ");
  await dispatch(input, "focusout");
  assert.deepEqual(view.changes[1], [null, "high"]);
});

test("Enter leaves the field only with commit on blur and outside text composition", async (t) => {
  const view = await mount(t, { provider: "codex", cli: cliWith([]), commitModelOnBlur: true });
  const input = modelInput();
  let blurs = 0;
  input.blur = () => {
    blurs += 1;
  };
  const press = async (init) => {
    const event = Object.assign(new window.Event("keydown", { bubbles: true, cancelable: true }), init);
    await act(async () => void input.dispatchEvent(event));
    return event.defaultPrevented;
  };

  assert.equal(await press({ key: "a" }), false);
  assert.equal(await press({ key: "Enter", isComposing: true }), false);
  assert.equal(blurs, 0);
  assert.equal(await press({ key: "Enter" }), true);
  assert.equal(blurs, 1);

  await view.update({ commitModelOnBlur: false });
  assert.equal(await press({ key: "Enter" }), false);
  assert.equal(blurs, 1);
});

test("a typed model that was not committed is still shown after the list came and went", async (t) => {
  const view = await mount(t, { provider: "codex", cli: cliWith([]), commitModelOnBlur: true });
  await type(modelInput(), "gpt-7");

  await view.update({ cli: cliWith(["gpt-6"]) });
  assert.equal(modelInput(), null);
  await choose(modelSelect(), "Custom…");

  assert.equal(modelInput().value, "gpt-7");
});

test("Refresh shows the CLI version, is disabled while refreshing, and disabled controls stay disabled", async (t) => {
  const view = await mount(t, { cli: cliWith(["opus"], { version: "2.1.0" }) });
  assert.equal(refresh().getAttribute("title"), "2.1.0");
  await click(refresh());
  assert.equal(view.refreshes.length, 1);
  assert.equal(refresh().disabled, false);

  await view.update({ refreshing: true });
  assert.equal(refresh().disabled, true);
  assert.equal(modelSelect().disabled, false);

  await view.update({ refreshing: false, disabled: true });
  assert.equal(refresh().disabled, true);
  assert.equal(modelSelect().disabled, true);
  assert.deepEqual(efforts().map((button) => button.disabled), [true, true, true, true, true, true]);

  await view.update({ compact: true });
  assert.equal(effortSelect().disabled, true);

  await view.update({ provider: "codex", cli: cliWith([]) });
  assert.equal(modelInput().disabled, true);
});
