import type { ReactNode } from "react";
import type { MarkedToken, Token, Tokens } from "marked";
import { CanvasText } from "./markdown/CanvasLink";
import { CodeOrGraph } from "./markdown/CodeBlock";
import { inline } from "./markdown/inline";
import TableFrame from "./markdown/TableFrame";

function listItem(item: Tokens.ListItem, i: number): ReactNode {
  return <li key={i} className={item.task ? "task" : undefined}>{blocks(item.tokens, !item.loose)}</li>;
}

function textBlock(text: Tokens.Text, tight: boolean, i: number): ReactNode {
  const content = text.tokens ? inline(text.tokens) : <CanvasText text={text.text} />;
  // rules-check: allow ts-12-index-key tokens of one parsed message never move
  return tight ? <span key={i}>{content}</span> : <p key={i}>{content}</p>;
}

function listBlock(list: Tokens.List, i: number): ReactNode {
  const items = list.items.map(listItem);
  // rules-check: allow ts-12-index-key tokens of one parsed message never move
  if (!list.ordered) return <ul key={i}>{items}</ul>;
  // rules-check: allow ts-12-index-key tokens of one parsed message never move
  return <ol key={i} start={typeof list.start === "number" && list.start !== 1 ? list.start : undefined}>{items}</ol>;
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
      case "text":
        return textBlock(t, tight, i);
      case "heading": {
        const H = `h${Math.min(Math.max(t.depth, 1), 6)}` as "h1";
        return <H key={i} className="md-h">{inline(t.tokens)}</H>;
      }
      case "code":
        return <CodeOrGraph key={i} code={t.text} lang={t.lang} />;
      case "blockquote":
        return <blockquote key={i}>{blocks(t.tokens)}</blockquote>;
      case "list":
        return listBlock(t, i);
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
