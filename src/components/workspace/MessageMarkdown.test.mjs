// Locks the elements each Markdown token renders as. Run: npm test.
import assert from "node:assert/strict";
import { after, before, test } from "node:test";
import { marked } from "marked";
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { createServer } from "vite";

let server, blocks, inline, OpenCanvasContext, OpenFileContext;

before(async () => {
  server = await createServer({
    configFile: false,
    optimizeDeps: { noDiscovery: true },
    server: { middlewareMode: true, watch: null, ws: false },
  });
  ({ blocks } = await server.ssrLoadModule("/src/components/workspace/MessageMarkdown.tsx"));
  ({ inline, OpenFileContext } = await server.ssrLoadModule("/src/components/workspace/markdown/inline.tsx"));
  ({ OpenCanvasContext } = await server.ssrLoadModule("/src/components/workspace/markdown/CanvasLink.tsx"));
});
after(() => server?.close());

const html = (nodes) => renderToStaticMarkup(createElement("div", null, nodes)).slice("<div>".length, -"</div>".length);
const markdown = (source) => html(blocks(marked.lexer(source)));

test("paragraphs, headings, quotes, rules and raw HTML", () => {
  assert.equal(markdown("One\n\nTwo"), "<p>One</p><p>Two</p>");
  assert.equal(markdown("## Plan"), '<h2 class="md-h">Plan</h2>');
  assert.equal(html(blocks([{ type: "heading", depth: 9, tokens: [] }, { type: "heading", depth: 0, tokens: [] }])),
    '<h6 class="md-h"></h6><h1 class="md-h"></h1>');
  assert.equal(markdown("> quoted"), "<blockquote><p>quoted</p></blockquote>");
  assert.equal(markdown("---"), "<hr/>");
  assert.equal(markdown("<div>x</div>"), '<p class="md-html">&lt;div&gt;x&lt;/div&gt;</p>');
});

test("a tight list keeps its text inline, a loose list wraps it in paragraphs", () => {
  assert.equal(markdown("- a\n- **b**"), "<ul><li><span>a</span></li><li><span><strong>b</strong></span></li></ul>");
  assert.equal(markdown("- a\n\n- b"), "<ul><li><p>a</p></li><li><p>b</p></li></ul>");
  assert.match(markdown("- [x] done"), /^<ul><li class="task"><input type="checkbox" disabled="" readOnly="" checked=""\/>/);
});

test("an ordered list states its start only when it is not 1", () => {
  assert.equal(markdown("1. a"), "<ol><li><span>a</span></li></ol>");
  assert.equal(markdown("3. a"), '<ol start="3"><li><span>a</span></li></ol>');
  assert.equal(markdown("0. a"), '<ol start="0"><li><span>a</span></li></ol>');
});

test("text blocks without inline tokens and unknown tokens keep their words", () => {
  assert.equal(html(blocks([{ type: "text", text: "bare" }])), "<p>bare</p>");
  assert.equal(html(blocks([{ type: "text", text: "bare" }], true)), "<span>bare</span>");
  assert.equal(html(blocks([{ type: "mystery", raw: "?!" }, { type: "mystery", raw: "" }, { type: "def", raw: "x" }])),
    "<p>?!</p>");
  assert.match(markdown("```js\nlet a;\n```"), /let a;/);
});

test("inline emphasis, code, breaks, escapes and raw HTML", () => {
  assert.equal(markdown("*a* **b** ~~c~~ `d`"), '<p><em>a</em> <strong>b</strong> <del>c</del> <code class="inline-code">d</code></p>');
  assert.equal(markdown("a  \nb"), "<p>a<br/>b</p>");
  assert.equal(markdown("\\*"), "<p>*</p>");
  assert.equal(markdown("a <i>b</i>"), "<p>a &lt;i&gt;b&lt;/i&gt;</p>");
  assert.equal(html(inline([{ type: "mystery", raw: "?!" }, { type: "mystery" }])), "?!");
  assert.equal(html(inline([{ type: "text", text: "x", tokens: [] }, { type: "text", text: "y", tokens: [{ type: "text", text: "z" }] }])),
    "x<span>z</span>");
  assert.equal(html(inline(undefined)), "");
});

test("links and images become a web button, a file chip or plain text", () => {
  assert.equal(markdown("[site](https://x.dev)"),
    '<p><button type="button" class="md-link" title="https://x.dev/">site</button></p>');
  assert.equal(markdown("![alt](https://x.dev/a.png)"),
    '<p><button type="button" class="md-link" title="https://x.dev/a.png">alt</button></p>');
  assert.equal(markdown("![](https://x.dev/a.png)"),
    '<p><button type="button" class="md-link" title="https://x.dev/a.png">https://x.dev/a.png</button></p>');
  assert.equal(markdown("[here](#top)"), "<p><span>here</span></p>");
  const chip = markdown("[**the** notes](/w/notes.md:3)");
  assert.match(chip, /^<p><span class="file-chip off" title="\/w\/notes\.md:3\nthe notes">/);
  assert.match(chip, /<span class="fc-name">notes\.md<\/span><span class="ln">:3<\/span>/);
  assert.match(markdown("[notes.md](/w/notes.md)"), /title="\/w\/notes\.md">/);
});

test("in a room an absolute file path is a button and an artboard path opens Canvas", () => {
  const within = (source) => html(createElement(OpenFileContext.Provider, { value: () => {} },
    createElement(OpenCanvasContext.Provider, { value: { folder: "/w", open() {} } }, blocks(marked.lexer(source)))));
  assert.match(within("[n](/w/notes.md)"),
    /^<p><button type="button" class="file-chip" title="\/w\/notes\.md\nn\nClick to view">/);
  assert.match(within("[n](notes.md)"), /<span class="file-chip off"/);
  assert.match(within("`.strix/canvas/Flow/Login.html`"), /title="\.strix\/canvas\/Flow\/Login\.html\nOpen in Canvas"/);
  // A web link is a button already, so a path inside it stays text.
  assert.equal(within("[.strix/canvas/Flow/Login.html](https://x.dev)"),
    '<p><button type="button" class="md-link" title="https://x.dev/">.strix/canvas/Flow/Login.html</button></p>');
});
