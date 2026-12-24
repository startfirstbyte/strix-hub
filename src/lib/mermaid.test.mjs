import assert from "node:assert/strict";
import { test } from "node:test";
import { canRenderGraph, graphImage, isMermaidLang, MAX_GRAPH_SOURCE, MERMAID_OPTIONS, ZOOM_MAX, ZOOM_MIN, zoomLevel } from "./mermaid.ts";

test("only the mermaid fence language and a bounded source are drawn", () => {
  assert.equal(isMermaidLang("mermaid"), true);
  assert.equal(isMermaidLang(" Mermaid title"), true);
  assert.equal(isMermaidLang("js"), false);
  assert.equal(isMermaidLang(undefined), false);
  assert.equal(canRenderGraph("flowchart LR\nA-->B"), true);
  assert.equal(canRenderGraph("  \n"), false);
  assert.equal(canRenderGraph("a".repeat(MAX_GRAPH_SOURCE + 1)), false);
});

test("a graph image takes its size from the viewBox and rejects an SVG without one", () => {
  const image = graphImage('<svg viewBox="0 0 642 152.5"><g/></svg>');
  assert.deepEqual([image.width, image.height], [642, 152.5]);
  assert.match(image.url, /^data:image\/svg\+xml;charset=utf-8,%3Csvg/);
  assert.equal(graphImage("<svg><g/></svg>"), null);
  assert.equal(graphImage('<svg viewBox="0 0 0 0"></svg>'), null);
});

test("zoom steps stay between 60% and 200% and reset returns to 100%", () => {
  let level = 1;
  for (let i = 0; i < 10; i++) level = zoomLevel(level, "in");
  assert.equal(level, ZOOM_MAX);
  for (let i = 0; i < 10; i++) level = zoomLevel(level, "out");
  assert.equal(level, ZOOM_MIN);
  assert.equal(zoomLevel(ZOOM_MIN, "reset"), 1);
  assert.equal(zoomLevel(1, "in"), 1.2);
});

test("a diagram that cannot be drawn leaves no node in the page", () => {
  // Without it, each failed render keeps Mermaid's error picture in document.body.
  assert.equal(MERMAID_OPTIONS.suppressErrorRendering, true);
});

test("labels are plain SVG text set by the root option that Mermaid 12 reads", () => {
  // HTML labels put <br> and &nbsp; in a <foreignObject>, and the <img> then fails to load the SVG.
  assert.equal(MERMAID_OPTIONS.htmlLabels, false);
  for (const [name, value] of Object.entries(MERMAID_OPTIONS)) {
    if (value && typeof value === "object") assert.equal("htmlLabels" in value, false, `${name}.htmlLabels is ignored`);
  }
});
