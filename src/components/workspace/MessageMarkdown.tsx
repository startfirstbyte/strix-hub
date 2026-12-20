import type { ReactNode } from "react";
import type { MarkedToken, Token, Tokens } from "marked";
import { CanvasText } from "./markdown/CanvasLink";
import { CodeOrGraph } from "./markdown/CodeBlock";
import { inline } from "./markdown/inline";
import TableFrame from "./markdown/TableFrame";

function listItem(item: Tokens.ListItem, i: number): ReactNode {
  return <li key={i} className={item.task ? "task" : undefined}>{blocks(item.tokens, !item.loose)}</li>;
}

/** `tight`: Compact list entry, the `text` block is now straight line instead of complete. */
export function blocks(tokens: Token[], tight = false): ReactNode[] {
  return tokens.map((tok, i) => {
    const t = tok as MarkedToken;
    switch (t.type) {
      case "space":
      case "def":
        return null;
      case "paragraph":
        return <p key={i}>{inline(t.tokens)}</p>;
      case "text": {
        const content = t.tokens ? inline(t.tokens) : <CanvasText text={t.text} />;
        // rules-check: allow ts-12-index-key tokens of one parsed message never move
        return tight ? <span key={i}>{content}</span> : <p key={i}>{content}</p>;
      }
      case "heading": {
        const H = `h${Math.min(Math.max(t.depth, 1), 6)}` as "h1";
        return <H key={i} className="md-h">{inline(t.tokens)}</H>;
      }
      case "code":
        return <CodeOrGraph key={i} code={t.text} lang={t.lang} />;
      case "blockquote":
        return <blockquote key={i}>{blocks(t.tokens)}</blockquote>;
      case "list": {
        const items = t.items.map(listItem);
        return t.ordered
          ? <ol key={i} start={typeof t.start === "number" && t.start !== 1 ? t.start : undefined}>{items}</ol>
          : <ul key={i}>{items}</ul>;
      }
      case "table":
        return <TableFrame key={i} table={t} />;
      case "hr":
        return <hr key={i} />;
      case "checkbox":
        return <input key={i} type="checkbox" checked={t.checked} disabled readOnly />;
      case "html":
        return <p key={i} className="md-html">{t.text}</p>;
      default:
        // Unprocessed token type: present in plain text, not lost.
        return "raw" in tok && tok.raw ? <p key={i}>{String(tok.raw)}</p> : null;
    }
  });
}
