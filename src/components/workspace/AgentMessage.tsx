import { createContext, useContext, useMemo, useState, type ReactNode } from "react";
import { marked, type MarkedToken, type Token, type Tokens } from "marked";
import { openUrl } from "@tauri-apps/plugin-opener";
import { Icon } from "../../lib/icons";
import { linkTarget, splitStatus, type FileRef, type ReplyStatus } from "../../lib/reply";

// Agent response is Markdown (#67). Do not use dangerouslySetInnerHTML: take the token from `marked.lexer`
// and set it straight to the React element, so the HTML in the
// message appears only as a word and all links go through `linkTarget` (http/https/file only).

const STATUS_LABEL: Record<ReplyStatus, string> = {
  done: "Done", ask: "Ask", blocked: "Blocked", plan: "Plan", wip: "WIP",
};

/** The copy has the temporary "Copied" response. */
function CopyButton({ text, label = "Copy", className = "mini-act" }: { text: string; label?: string; className?: string }) {
  const [copied, setCopied] = useState(false);
  return (
    <button className={className} title="Copy to clipboard"
      onClick={() => {
        void navigator.clipboard.writeText(text).then(() => {
          setCopied(true);
          setTimeout(() => setCopied(false), 1500);
        });
      }}>
      {copied ? Icon.check(14) : Icon.copy(14)}{copied ? "Copied" : label}
    </button>
  );
}

/** Strix doesn't open files with an external program. */
const OpenFileContext = createContext<((f: FileRef) => void) | null>(null);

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

function inline(tokens: Token[] | undefined): ReactNode[] {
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

function CodeBlock({ code, lang }: { code: string; lang?: string }) {
  const label = (lang ?? "").trim().split(/\s+/)[0];
  return (
    <div className="code-block">
      <div className="cb-head">
        <span className="cb-lang mono">{label || "text"}</span>
        <CopyButton text={code} className="mini-act" />
      </div>
      <pre className="mono"><code>{code}</code></pre>
    </div>
  );
}

function listItem(item: Tokens.ListItem, i: number): ReactNode {
  return <li key={i} className={item.task ? "task" : undefined}>{blocks(item.tokens, !item.loose)}</li>;
}

function cell(c: Tokens.TableCell, i: number, header: boolean): ReactNode {
  const style = c.align ? { textAlign: c.align } : undefined;
  return header ? <th key={i} style={style}>{inline(c.tokens)}</th> : <td key={i} style={style}>{inline(c.tokens)}</td>;
}

/** `tight`: Compact list entry, the `text` block is now straight line instead of complete. */
function blocks(tokens: Token[], tight = false): ReactNode[] {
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
        return <CodeBlock key={i} code={t.text} lang={t.lang} />;
      case "blockquote":
        return <blockquote key={i}>{blocks(t.tokens)}</blockquote>;
      case "list": {
        const items = t.items.map(listItem);
        return t.ordered
          ? <ol key={i} start={typeof t.start === "number" && t.start !== 1 ? t.start : undefined}>{items}</ol>
          : <ul key={i}>{items}</ul>;
      }
      case "table":
        return (
          <div key={i} className="md-table">
            <table>
              <thead><tr>{t.header.map((c, j) => cell(c, j, true))}</tr></thead>
              <tbody>{t.rows.map((r, j) => <tr key={j}>{r.map((c, k) => cell(c, k, false))}</tr>)}</tbody>
            </table>
          </div>
        );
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

/** Provider reply with Markdown content and actions below the message. */
export default function AgentMessage({ meta, timestamp, body, onOpenFile, children }: {
  meta: ReactNode;
  timestamp: string;
  body: string;
  /** Click on the chip file: open the viewframe. Otherwise the chip won't click. */
  onOpenFile?: (f: FileRef) => void;
  children?: ReactNode;
}) {
  const [raw, setRaw] = useState(false);
  const parsed = useMemo(() => {
    const { status, rest } = splitStatus(body);
    const tokens = marked.lexer(rest, { gfm: true, breaks: true }).filter((t) => t.type !== "space");
    // The first paragraph is the quotation next to the badge.
    const lead = status && tokens[0]?.type === "paragraph" ? (tokens.shift() as Tokens.Paragraph) : null;
    return { status, lead, tokens };
  }, [body]);
  const hasBody = body.trim().length > 0;

  return (
    <OpenFileContext.Provider value={onOpenFile ?? null}>
    <div className="them">
      <div className="meta">
        {meta}
      </div>
      <div className="reply-content">
        {hasBody && (raw ? <pre className="mono reply-raw">{body}</pre> : (
          <>
            {parsed.status && (
              <div className={`status-row${parsed.tokens.length ? " has-body" : ""}`}>
                <span className={`badge-status st-${parsed.status}`}>{STATUS_LABEL[parsed.status]}</span>
                {parsed.lead && <div className="lead">{inline(parsed.lead.tokens)}</div>}
              </div>
            )}
            {parsed.tokens.length > 0 && <div className="md-reply">{blocks(parsed.tokens)}</div>}
          </>
        ))}
        {children}
      </div>
      <div className="meta reply-footer">
        {hasBody && (
          <span className="msg-actions">
            <button className="mini-act" aria-pressed={raw} title={raw ? "Show formatted reply" : "Show raw text"}
              onClick={() => setRaw((r) => !r)}>
              {raw ? "Formatted" : "Raw"}
            </button>
            <CopyButton text={body} />
          </span>
        )}
        <span>{timestamp}</span>
      </div>
    </div>
    </OpenFileContext.Provider>
  );
}
