import { useMemo, useSyncExternalStore } from "react";
import { marked } from "marked";

function subscribeTheme(update: () => void) {
  const media = window.matchMedia?.("(prefers-color-scheme: dark)");
  media?.addEventListener?.("change", update);
  const observer = typeof MutationObserver === "undefined" ? null : new MutationObserver(update);
  observer?.observe(document.documentElement, { attributes: true, attributeFilter: ["data-theme"] });
  return () => {
    media?.removeEventListener?.("change", update);
    observer?.disconnect();
  };
}

function themeStyles() {
  if (typeof getComputedStyle === "undefined") return "";
  const root = getComputedStyle(document.documentElement);
  return ["ink", "surface", "sunk", "line"].map((name) =>
    `--${name}:${root.getPropertyValue?.("--" + name) ?? ""};`).join("");
}

export default function MarkdownPreview({ name, text }: { name: string; text: string }) {
  const theme = useSyncExternalStore(subscribeTheme, themeStyles);
  const html = useMemo(() => marked.parse(text, { async: false }), [text]);
  const doc = useMemo(() => `<!doctype html><meta charset="utf-8"><style>
    :root{${theme}}
    body{font:16px/1.7 system-ui,sans-serif;color:var(--ink);background:var(--surface);padding:20px 24px;margin:auto;max-width:72ch;overflow-wrap:anywhere}
    pre,code{font:14px ui-monospace,monospace;background:var(--sunk)}
    pre{padding:12px;border-radius:8px;overflow:auto}img{max-width:100%}
    table{border-collapse:collapse}td,th{border:1px solid var(--line);padding:4px 8px}a{color:inherit}
  </style>${html}`, [theme, html]);
  return <iframe className="pv-body pv-md" title={name} sandbox="" srcDoc={doc} />;
}
