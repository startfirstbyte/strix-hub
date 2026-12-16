import { createContext, useContext, useEffect, useRef, useState, type ReactNode } from "react";
import type { MarkedToken, Token, Tokens } from "marked";
import { openUrl } from "@tauri-apps/plugin-opener";
import { Icon } from "../../lib/icons";
import { linkTarget, type FileRef } from "../../lib/reply";
import { canRenderGraph, isMermaidLang } from "../../lib/mermaid";
import ExpandDialog from "./ExpandDialog";
import GraphBlock from "./GraphBlock";

export function RawToggle({ raw, onToggle }: { raw: boolean; onToggle: () => void }) {
  return (
    <button type="button" className="mini-act" aria-pressed={raw}
      title={raw ? "Show formatted reply" : "Show raw text"} onClick={onToggle}>
      {raw ? "Formatted" : "Raw"}
    </button>
  );
}

export function CopyButton({ text }: { text: string }) {
  const [label, setLabel] = useState("Copy");
  useEffect(() => {
    if (label === "Copy") return;
    const timer = setTimeout(() => setLabel("Copy"), 1500);
    return () => clearTimeout(timer);
  }, [label]);

  async function copy() {
    try {
      await navigator.clipboard.writeText(text);
      setLabel("Copied");
    } catch {
      setLabel("Copy failed");
    }
  }

  return (
    <button type="button" className="mini-act" title="Copy to clipboard" aria-live="polite" onClick={copy}>
      {label === "Copied" ? Icon.check(14) : Icon.copy(14)}{label}
    </button>
  );
}

/** Strix doesn't open files with an external program. */
export const OpenFileContext = createContext<((f: FileRef) => void) | null>(null);

function FileChip({ file, text }: { file: FileRef; text: string }) {
  const onOpen = useContext(OpenFileContext);
  const label = (
    <>
      {Icon.file(13)}
      <span className="fc-name">{file.name}</span>
      {file.lines && <span className="ln">:{file.lines}</span>}
    </>
  );
  const extra = text && text !== file.name && text !== file.path ? `\n${text}` : "";
  const title = `${file.path}${file.lines ? `:${file.lines}` : ""}${extra}`;
  if (!file.absolute || !onOpen) {
    return <span className="file-chip off" title={title}>{label}</span>;
  }
  return (
    <button type="button" className="file-chip" title={`${title}\nClick to view`} onClick={() => onOpen(file)}>
      {label}
    </button>
  );
}

/** The mere letter of an inline sequence of tokens, used for the title of the chip. */
function plain(tokens: Token[] | undefined): string {
  return (tokens ?? []).map((t) => ("tokens" in t && t.tokens ? plain(t.tokens) : "text" in t ? String(t.text) : "")).join("");
}

function renderLink(href: string, tokens: Token[] | undefined, text: string, key: number): ReactNode {
  const target = linkTarget(href);
  if (target.kind === "file") return <FileChip key={key} file={target.file} text={plain(tokens) || text} />;
  const children = tokens?.length ? inline(tokens) : text;
  if (target.kind === "url") {
    // Button instead of <a href>: right-clicking on the a tag will navigate the entire app window.
    return (
      <button key={key} type="button" className="md-link" title={target.url} onClick={() => void openUrl(target.url).catch((e) => console.warn("Could not open link", target.url, e))}>
        {children}
      </button>
    );
  }
  return <span key={key}>{children}</span>;
}

// Render HTML tokens as React text and route links through linkTarget.
export function inline(tokens: Token[] | undefined): ReactNode[] {
  return (tokens ?? []).map((tok, i) => {
    const t = tok as MarkedToken;
    switch (t.type) {
      case "text":
        return t.tokens?.length ? <span key={i}>{inline(t.tokens)}</span> : t.text;
      case "escape":
        return t.text;
      case "strong":
        return <strong key={i}>{inline(t.tokens)}</strong>;
      case "em":
        return <em key={i}>{inline(t.tokens)}</em>;
      case "del":
        return <del key={i}>{inline(t.tokens)}</del>;
      case "codespan":
        return <code key={i} className="inline-code">{t.text}</code>;
      case "br":
        return <br key={i} />;
      case "link":
        return renderLink(t.href, t.tokens, t.text, i);
      case "image":
        // It doesn't create images: the remote image will automatically upload. It's like any other link.
        return renderLink(t.href, undefined, t.text || t.href, i);
      case "checkbox":
        return <input key={i} type="checkbox" checked={t.checked} disabled readOnly />;
      case "html":
        return t.text;
      default:
        return "raw" in tok ? String(tok.raw) : null;
    }
  });
}

/** Diagrams are drawn only in provider replies. User messages show diagram source as code. */
export const GraphContext = createContext(false);

function CodeBlock({ code, lang, note }: { code: string; lang?: string; note?: string }) {
  const label = (lang ?? "").trim().split(/\s+/)[0];
  return (
    <div className="code-block">
      <div className="cb-head">
        <span className="cb-lang mono">{label || "text"}</span>
        {note && <span className="cb-note">{note}</span>}
        <CopyButton text={code} />
      </div>
      <pre className="mono"><code>{code}</code></pre>
    </div>
  );
}

function CodeOrGraph({ code, lang }: { code: string; lang?: string }) {
  const graphs = useContext(GraphContext);
  if (!graphs || !isMermaidLang(lang) || !canRenderGraph(code)) return <CodeBlock code={code} lang={lang} />;
  return <GraphBlock code={code} fallback={(note) => <CodeBlock code={code} lang={lang} note={note} />} />;
}

function listItem(item: Tokens.ListItem, i: number): ReactNode {
  return <li key={i} className={item.task ? "task" : undefined}>{blocks(item.tokens, !item.loose)}</li>;
}

function cell(c: Tokens.TableCell, i: number, header: boolean): ReactNode {
  const style = c.align ? { textAlign: c.align } : undefined;
  return header ? <th key={i} style={style}>{inline(c.tokens)}</th> : <td key={i} style={style}>{inline(c.tokens)}</td>;
}

function TableFrame({ table }: { table: Tokens.Table }) {
  const [expanded, setExpanded] = useState(false);
  const trigger = useRef<HTMLButtonElement>(null);
  const columns = table.header.length;
  const rows = table.rows.length;
  const title = `Table · ${columns} column${columns === 1 ? "" : "s"} × ${rows} row${rows === 1 ? "" : "s"}`;
  const content = (
    <div className="md-table" role="region" aria-label={title} tabIndex={0}>
      <table>
        <thead><tr>{table.header.map((c, j) => cell(c, j, true))}</tr></thead>
        <tbody>{table.rows.map((r, j) => <tr key={j}>{r.map((c, k) => cell(c, k, false))}</tr>)}</tbody>
      </table>
    </div>
  );
  return (
    <div className="md-frame">
      <div className="md-frame-head">
        <span>{title}</span>
        <CopyButton text={table.raw} />
        <button type="button" className="mini-act" ref={trigger} aria-haspopup="dialog"
          onClick={() => {
            // WebKit may skip focus on click. Give the dialog a trigger to restore focus to.
            trigger.current?.focus();
            setExpanded(true);
          }}>Expand</button>
      </div>
      {content}
      {expanded && (
        <ExpandDialog title={title} actions={<CopyButton text={table.raw} />} onClose={() => setExpanded(false)}>
          {content}
        </ExpandDialog>
      )}
    </div>
  );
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
        return tight ? <span key={i}>{t.tokens ? inline(t.tokens) : t.text}</span> : <p key={i}>{t.tokens ? inline(t.tokens) : t.text}</p>;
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
