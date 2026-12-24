import { useEffect, useMemo, useRef, useState } from "react";
import { marked } from "marked";
import { hub, type Attachment } from "../../lib/api";
import { Icon } from "../../lib/icons";
import type { FileRef } from "../../lib/reply";

interface Loaded {
  text: string | null;
  data_url: string | null;
  mime?: string;
  path?: string;
  truncated?: boolean;
}

/** `185–239` / `185` → [185, 239] / [185, 185]. */
function lineRange(lines: string | null | undefined): [number, number] | null {
  const m = /^(\d+)(?:–(\d+))?$/.exec(lines ?? "");
  if (!m) return null;
  const a = Number(m[1]);
  return [a, m[2] ? Number(m[2]) : a];
}

/**
 * View the file: attachment file (`file`) or on-board file from chip file in Chat (`local`).
 * Content marketing, not open with external programs: zoom, markdown with Preview and Source,
 * The other letter is written in the alphabet (the chip file is about a line, and then the chip is numbered and lit).
 */
export default function FileViewer({ file, local, onClose }: { file?: Attachment; local?: FileRef; onClose: () => void }) {
  const [data, setData] = useState<Loaded | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [source, setSource] = useState(false);
  const [zoom, setZoom] = useState(1);
  const firstHit = useRef<HTMLSpanElement>(null);
  const key = file ? `a${file.id}` : `l${local?.path}`;

  useEffect(() => {
    // eslint-disable-next-line react-hooks/set-state-in-effect -- clears the previous file before loading the next one.
    setData(null);
    setError(null);
    const load: Promise<Loaded> = file ? hub.file(file.id) : hub.localFile(local!.path);
    load.then(setData).catch((e) => setError(String(e)));
  // eslint-disable-next-line react-hooks/exhaustive-deps -- `key` identifies the file; `file` and `local` get new objects on re-render.
  }, [key]);

  const name = file?.name ?? local?.name ?? "";
  const path = file ? `${file.path}${file.from ? `, ${file.from}` : ""}` : (data?.path ?? local?.path ?? "");
  const mime = file?.mime ?? data?.mime ?? "";
  const range = local ? lineRange(local.lines) : null;
  const isMd = /\.(md|markdown|mdx)$/i.test(name);
  // There's a line, and we'll look at the source to see the line.
  const showSource = source || !!range;
  const text = data?.text ?? null;
  // The room re-renders while agents work, so a large file is parsed and split only when it changes.
  // Markdown written by the agent is in the iframe sandbox, no script running, no common origin.
  const doc = useMemo(() => {
    const html = text && isMd && !showSource ? marked.parse(text, { async: false }) as string : "";
    return `<!doctype html><meta charset="utf-8"><style>body{font:16px/1.7 system-ui,sans-serif;color:#1F2B28;margin:24px;max-width:72ch}pre,code{font-family:ui-monospace,monospace;font-size:14px}pre{background:#E6EBE8;padding:12px;border-radius:8px;overflow:auto}img{max-width:100%}table{border-collapse:collapse}td,th{border:1px solid #C9D2CD;padding:4px 8px}</style>${html}`;
  }, [text, isMd, showSource]);
  const [first, last] = range ?? [];
  const numberedLines = useMemo(() => {
    if (text === null || first === undefined || last === undefined) return null;
    return text.split("\n").map((line, i) => {
      const n = i + 1;
      const hit = n >= first && n <= last;
      return (
        // rules-check: allow ts-12-index-key lines of one file never move
        <span key={i} ref={hit && n === first ? firstHit : undefined} className={hit ? "fv-line hit" : "fv-line"}>
          <span className="fv-no">{n}</span>{line}{"\n"}
        </span>
      );
    });
  }, [text, first, last]);

  useEffect(() => { firstHit.current?.scrollIntoView({ block: "center" }); }, [data, showSource]);

  return (
    <div className="scrim" onClick={onClose}>
      <div className="dialog wide" role="dialog" aria-labelledby="fv" onClick={(e) => e.stopPropagation()} style={{ height: "86vh" }}>
        <div className="row">
          <div className="grow" style={{ minWidth: 0 }}>
            <h2 id="fv">{name}{range && <span className="muted small"> :{local?.lines}</span>}</h2>
            <div className="small muted" style={{ overflowWrap: "anywhere" }}>{path}</div>
          </div>
          {isMd && (
            <div className="seg" role="group" aria-label="View">
              <button aria-pressed={!showSource} onClick={() => setSource(false)} disabled={!!range}>Preview</button>
              <button aria-pressed={showSource} onClick={() => setSource(true)}>Source</button>
            </div>
          )}
          {data?.data_url && (
            <>
              <button className="btn icon-btn" aria-label="Zoom out" onClick={() => setZoom((z) => Math.max(0.25, z - 0.25))}>{Icon.minus(16)}</button>
              <button className="btn icon-btn" aria-label="Zoom in" onClick={() => setZoom((z) => Math.min(4, z + 0.25))}>{Icon.plus(16)}</button>
            </>
          )}
          <button className="btn icon-btn" aria-label="Close" onClick={onClose}>{Icon.x()}</button>
        </div>
        {data?.truncated && <p className="small muted" style={{ margin: 0 }}>Showing the first 2 MB of this file.</p>}
        <div style={{ flex: 1, minHeight: 0, overflow: "auto" }}>
          {error && <p className="err">{error}</p>}
          {!data && !error && <p className="muted">Loading…</p>}
          {data?.data_url && mime.startsWith("image/") && (
            <img className="viewer-img" src={data.data_url} alt={name} style={{ transform: `scale(${zoom})`, transformOrigin: "top center" }} />
          )}
          {data?.data_url && !mime.startsWith("image/") && <p className="muted">This file type can't be previewed. Open it from the project folder.</p>}
          {data?.text != null && isMd && !showSource && (
            <iframe title={name} sandbox="" srcDoc={doc} style={{ width: "100%", height: "100%", border: 0, background: "#fff", borderRadius: 8 }} />
          )}
          {text !== null && (!isMd || showSource) && (range
            ? <pre className="fv-lines">{numberedLines}</pre>
            : <pre>{text}</pre>)}
        </div>
      </div>
    </div>
  );
}
