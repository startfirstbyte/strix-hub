import { createContext, useContext, type ReactNode } from "react";
import type { MarkedToken, Token } from "marked";
import { openUrl } from "@tauri-apps/plugin-opener";
import { Icon } from "../../../lib/icons";
import { linkTarget, type FileRef } from "../../../lib/reply";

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
