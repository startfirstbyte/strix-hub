import assert from "node:assert/strict";
import { test } from "node:test";
import { closePanel, finishClosing, NO_SIDE_PANELS, openPanel, parseOpenedPanels, shownPanels } from "./sidePanels.ts";

const both = openPanel(openPanel(NO_SIDE_PANELS, "info"), "canvas");

test("both panels show when they fit, else only the last opened one", () => {
  assert.deepEqual(shownPanels(both, true), ["info", "canvas"]);
  assert.deepEqual(shownPanels(both, false), ["canvas"]);
  assert.deepEqual(shownPanels(openPanel(both, "info"), false), ["info"]);
  assert.equal(openPanel(both, "canvas"), both, "opening the last opened panel again changes nothing");
});

test("closing one panel keeps the other one when both fit", () => {
  const closing = closePanel(both, "canvas", true);
  assert.deepEqual(closing, { opened: ["info"], closing: "canvas" });
  assert.deepEqual(finishClosing(closing), { opened: ["info"], closing: null });
  assert.deepEqual(openPanel(closing, "canvas"), both, "opening it again stops the close");
});

test("closing the only panel in a narrow window does not bring back the one behind it", () => {
  assert.deepEqual(closePanel(both, "canvas", false), { opened: [], closing: "canvas" });
  assert.equal(closePanel(both, "info", false), both, "a panel that does not show cannot close");
  assert.equal(closePanel(NO_SIDE_PANELS, "info", true), NO_SIDE_PANELS);
});

test("a stored value keeps only known panels, once each, in order", () => {
  assert.deepEqual(parseOpenedPanels(["canvas", "info", "canvas", "files", 3]), ["canvas", "info"]);
  assert.deepEqual(parseOpenedPanels({ opened: ["info"] }), []);
});

test("preview and canvas swap instantly while info stays open only when space permits", () => {
  const preview = openPanel(both, "preview");
  assert.deepEqual(shownPanels(preview, true), ["info", "preview"]);
  assert.deepEqual(closePanel(preview, "preview", true), both);
  const canvas = openPanel(preview, "canvas");
  assert.deepEqual(shownPanels(canvas, true), ["info", "canvas"]);
  assert.deepEqual(closePanel(canvas, "canvas", true), { opened: ["info", "preview"], closing: null });
  assert.deepEqual(shownPanels(preview, false), ["preview"]);
  assert.deepEqual(closePanel(preview, "preview", false), { opened: [], closing: "preview" });
  assert.deepEqual(parseOpenedPanels(preview.opened), both.opened);
});
