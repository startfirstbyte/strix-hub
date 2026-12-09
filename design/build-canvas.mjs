// Dựng các board trong design/strix-ui/*.dc.html thành file HTML tự chứa cho canvas của Strix:
//   .strix/canvas/<page>/<Tên>.html
// Chạy từ gốc dự án: node design/build-canvas.mjs
//
// Board gốc dùng runtime Canvas (support.js, font Google, <sc-for>, <sc-if>, <dc-import>).
// Bản dựng không tải gì từ mạng: font nhúng dạng data URI, runtime nhỏ nằm ngay trong file,
// không dùng eval (CSP của canvas không cho `unsafe-eval`).
import fs from "node:fs";
import path from "node:path";

const root = path.resolve(import.meta.dirname, "..");
const srcDir = path.join(root, "design", "strix-ui");
const outDir = path.join(root, ".strix", "canvas");

const FONTS = [
  ["Be Vietnam Pro", 400, "@fontsource/be-vietnam-pro/files/be-vietnam-pro-latin-400-normal.woff2"],
  ["Be Vietnam Pro", 500, "@fontsource/be-vietnam-pro/files/be-vietnam-pro-latin-500-normal.woff2"],
  ["Be Vietnam Pro", 600, "@fontsource/be-vietnam-pro/files/be-vietnam-pro-latin-600-normal.woff2"],
  ["JetBrains Mono", 400, "@fontsource/jetbrains-mono/files/jetbrains-mono-latin-400-normal.woff2"],
];
const fontCss = FONTS.map(([family, weight, file]) => {
  const b64 = fs.readFileSync(path.join(root, "node_modules", file)).toString("base64");
  return `@font-face{font-family:'${family}';font-weight:${weight};font-style:normal;font-display:swap;src:url(data:font/woff2;base64,${b64}) format('woff2')}`;
}).join("\n");

const read = (name) => fs.readFileSync(path.join(srcDir, `${name}.dc.html`), "utf8");

/** Tách một board: style, template, script, props. */
function parse(name) {
  const html = read(name);
  const helmet = /<helmet>([\s\S]*?)<\/helmet>/.exec(html)?.[1] ?? "";
  const styles = [...helmet.matchAll(/<style>([\s\S]*?)<\/style>/g)].map((m) => m[1]);
  let template = /<x-dc>([\s\S]*?)<\/x-dc>/.exec(html)[1].replace(/<helmet>[\s\S]*?<\/helmet>/, "");
  const sm = /<script type="text\/x-dc"[^>]*data-props='([^']*)'[^>]*>([\s\S]*?)<\/script>/.exec(html);
  return { styles, template, props: JSON.parse(sm[1].replace(/&quot;/g, '"')), code: sm[2] };
}

/** Thay <dc-import name="X"> bằng template của X, gộp style. */
function inline(board, seen = []) {
  const styles = [...board.styles];
  const template = board.template.replace(
    /<dc-import\b[^>]*name="([^"]+)"[^>]*>(?:\s*<\/dc-import>)?/g,
    (_, name) => {
      if (seen.includes(name)) throw new Error(`dc-import vòng: ${[...seen, name].join(" > ")}`);
      const sub = inline(parse(name), [...seen, name]);
      styles.push(...sub.styles);
      return sub.template;
    },
  );
  return { ...board, styles, template };
}

/** <sc-for>/<sc-if> thành <template>: bộ phân tích HTML không bỏ chúng trong <select>, <table>. */
function normalize(template) {
  return template
    .replace(/<sc-for\b([^>]*)>/g, (_, a) => `<template data-for${a.replace(/\shint-[a-z-]+="[^"]*"/g, "")}>`)
    .replace(/<sc-if\b([^>]*)>/g, (_, a) => `<template data-if${a.replace(/\shint-[a-z-]+="[^"]*"/g, "")}>`)
    .replace(/<\/sc-(for|if)>/g, "</template>")
    .replace(/href="[A-Za-z]+\.dc\.html"/g, 'href="#"');
}

const RUNTIME = String.raw`
class DCLogic {
  constructor(props) { this.props = props; this.state = {}; }
  setState(p) {
    this.state = { ...this.state, ...(typeof p === "function" ? p(this.state) : p) };
    queueMicrotask(rerender);
  }
}
const INTERP = /\{\{\s*([^}]*?)\s*\}\}/g;
function lookup(expr, scope) {
  if (expr === "true") return true;
  if (expr === "false") return false;
  if (expr === "null" || expr === "undefined") return undefined;
  if (/^-?\d+(\.\d+)?$/.test(expr)) return Number(expr);
  let v = scope;
  for (const k of expr.split(".")) { if (v == null) return undefined; v = v[k]; }
  return v;
}
const text = (s, scope) => s.replace(INTERP, (_, e) => { const v = lookup(e, scope); return v == null ? "" : String(v); });
const truthy = (v) => v !== false && v !== "false" && v != null && v !== 0 && v !== "";
function renderNodes(nodes, scope, parent) {
  for (const n of nodes) {
    if (n.nodeType === 3) { parent.appendChild(document.createTextNode(text(n.nodeValue, scope))); continue; }
    if (n.nodeType !== 1) continue;
    if (n.localName === "template") {
      if (n.hasAttribute("data-for")) {
        const as = n.getAttribute("as");
        for (const item of lookup(n.getAttribute("list").replace(/^\{\{\s*|\s*\}\}$/g, ""), scope) ?? []) {
          const s = Object.create(scope); s[as] = item;
          renderNodes(n.content.childNodes, s, parent);
        }
      } else if (n.hasAttribute("data-if")) {
        if (truthy(lookup(n.getAttribute("value").replace(/^\{\{\s*|\s*\}\}$/g, ""), scope))) renderNodes(n.content.childNodes, scope, parent);
      }
      continue;
    }
    const el = document.createElementNS(n.namespaceURI, n.localName);
    let value;
    for (const a of n.attributes) {
      const whole = /^\{\{\s*([^}]*?)\s*\}\}$/.exec(a.value);
      if (/^on[a-z]+$/.test(a.name)) {
        const fn = whole && lookup(whole[1], scope);
        if (typeof fn === "function") el.addEventListener(a.name.slice(2), (e) => fn(e));
      } else {
        const v = whole ? String(lookup(whole[1], scope) ?? "") : text(a.value, scope);
        el.setAttribute(a.name, v);
        if (a.name === "value") value = v;
      }
    }
    renderNodes(n.childNodes, scope, el);
    // textarea, input, select: thuộc tính value không đổi giá trị đang hiện, phải gán thuộc tính DOM.
    if (value !== undefined && "value" in el) el.value = value;
    parent.appendChild(el);
  }
}
let logic, rootEl, tpl;
function rerender() {
  const vals = logic.renderVals();
  const frag = document.createDocumentFragment();
  renderNodes(tpl.content.childNodes, vals, frag);
  rootEl.replaceChildren(frag);
}
function boot(Component, props) {
  tpl = document.getElementById("dc-template");
  rootEl = document.getElementById("dc-root");
  logic = new Component(props);
  rerender();
}
`;

function build(name) {
  const b = inline(parse(name));
  const defaults = Object.fromEntries(
    Object.entries(b.props)
      .filter(([k, v]) => !k.startsWith("$") && v && typeof v === "object" && "default" in v)
      .map(([k, v]) => [k, v.default]),
  );
  const styles = [...new Set(b.styles)].join("\n");
  const title = /<title>([^<]*)<\/title>/.exec(read(name))?.[1] ?? name;
  return `<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<title>${title}</title>
<style>
${fontCss}
${styles}
</style>
</head>
<body>
<div id="dc-root"></div>
<template id="dc-template">
${normalize(b.template)}
</template>
<script>
${RUNTIME}
const Component = (() => {
${b.code}
return Component;
})();
boot(Component, ${JSON.stringify(defaults)});
</script>
</body>
</html>
`;
}

const meta = JSON.parse(fs.readFileSync(path.join(srcDir, "canvas.json"), "utf8"));
let total = 0;
for (const [file, info] of Object.entries(meta.boards)) {
  const name = file.replace(/\.dc\.html$/, "");
  const dir = path.join(outDir, info.page);
  fs.mkdirSync(dir, { recursive: true });
  const out = build(name);
  fs.writeFileSync(path.join(dir, `${name}.html`), out);
  total += out.length;
  console.log(`${info.page}/${name}.html  ${(out.length / 1024).toFixed(0)} KB`);
}
console.log(`xong: ${Object.keys(meta.boards).length} board, ${(total / 1024).toFixed(0)} KB`);
