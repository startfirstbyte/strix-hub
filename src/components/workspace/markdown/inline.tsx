import { createContext, useContext, type ReactNode } from "react";
import type { MarkedToken, Token } from "marked";
import { focusTrigger, usePreviewPressed } from "../preview/previewItem";
import { Icon } from "../../../lib/icons";
import { linkTarget, type FileRef } from "../../../lib/reply";
import { CanvasChip, CanvasPath, CanvasText, OpenCanvasContext, useCanvasTarget } from "./CanvasLink";
import ExternalLink from "./ExternalLink";

/** Strix doesn't open files with an external program. */
export const OpenFileContext = createContext<((f: FileRef) => void) | null>(null);

function FileChip({ file, text }: { file: FileRef; text: string }) {
  const pressed = usePreviewPressed();
  const onOpen = useContext(OpenFileContext);
  const canvas = useCanvasTarget(file.path);
  if (canvas) return <CanvasChip canvasRef={canvas.ref} path={file.path} onOpen={canvas.open} />;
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
    <button type="button" aria-pressed={pressed({ kind: "local", file })} className="file-chip" title={`${title}\nClick to view`}
      onClick={(event) => {
        focusTrigger(event);
        onOpen(file);
      }}>
      {label}
    </button>
  );
}

function CodeSpan({ text }: { text: string }) {
  return <CanvasPath path={text} fallback={<code className="inline-code">{text}</code>} />;
}

function plainToken(token: Token): string {
  if ("tokens" in token && token.tokens) return plain(token.tokens);
  return "text" in token ? String(token.text) : "";
}

/** The mere letter of an inline sequence of tokens, used for the title of the chip. */
function plain(tokens: Token[] | undefined): string {
  return (tokens ?? []).map(plainToken).join("");
}

function renderLink(href: string, tokens: Token[] | undefined, text: string, key: number): ReactNode {
  const target = linkTarget(href);
  if (target.kind === "file") return <FileChip key={key} file={target.file} text={plain(tokens) || text} />;
  // A chip is a button, which must not sit inside the button of an external link.
  const children = (
    <OpenCanvasContext.Provider value={null}>{tokens?.length ? inline(tokens) : text}</OpenCanvasContext.Provider>
  );
  if (target.kind === "url") {
    return <ExternalLink key={key} url={target.url}>{children}</ExternalLink>;
  }
  return <span key={key}>{children}</span>;
}

/** Text with inline tokens of its own is a span of them; plain text may name artboards. */
function renderText(tokens: Token[] | undefined, text: string, key: number): ReactNode {
  return tokens?.length ? <span key={key}>{inline(tokens)}</span> : <CanvasText key={key} text={text} />;
}

// Render HTML tokens as React text and route links through linkTarget.
export function inline(tokens: Token[] | undefined): ReactNode[] {
  return (tokens ?? []).map((tok, i) => {
    const t = tok as MarkedToken;
    switch (t.type) {
      case "text":
        return renderText(t.tokens, t.text, i);
      case "escape":
        return t.text;
      case "strong":
        return <strong key={i}>{inline(t.tokens)}</strong>;
      case "em":
        return <em key={i}>{inline(t.tokens)}</em>;
      case "del":
        return <del key={i}>{inline(t.tokens)}</del>;
      case "codespan":
        // rules-check: allow ts-12-index-key tokens of one parsed message never move
        return <CodeSpan key={i} text={t.text} />;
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
