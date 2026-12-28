import assert from "node:assert/strict";
import { after, before, test } from "node:test";
import { parseHTML } from "linkedom";
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { createServer } from "vite";

let server, TimelineItem;

before(async () => {
  server = await createServer({
    configFile: false,
    optimizeDeps: { noDiscovery: true },
    server: { middlewareMode: true, watch: null, ws: false },
  });
  ({ default: TimelineItem } = await server.ssrLoadModule("/src/components/workspace/chat/TimelineItem.tsx"));
});

after(() => server?.close());

test("the line of a decided MCP card shows the server and tool, not the arguments", () => {
  const command = 'codegraph · codegraph_explore\n{\n  "query": "private words"\n}';
  const p = { tool_name: "McpTool", command, rules: [], rule: "", status: "approved", from: "Claude", delivery: null };
  const html = renderToStaticMarkup(createElement(TimelineItem, { item: { kind: "perm", p } }));
  const line = parseHTML(`<html><body>${html}</body></html>`).document.querySelector(".event");

  assert.match(line.textContent, /Claude: codegraph · codegraph_explore$/);
  assert.doesNotMatch(line.textContent, /private words|query/);
  assert.match(line.getAttribute("title"), /private words/);
});
