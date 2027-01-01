import { useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { hub, type Attachment } from "../../lib/api";
import { Icon } from "../../lib/icons";
import type { FileRef } from "../../lib/reply";
import { CopyButton } from "../workspace/markdown/MessageActions";
import ImageStage from "../workspace/preview/ImageStage";
import MarkdownPreview from "../workspace/preview/MarkdownPreview";
import OpenFolderButton from "../workspace/preview/OpenFolderButton";
import PreviewHead from "../workspace/preview/PreviewHead";

/** More numbered rows than this freeze the webview. */
const MAX_NUMBERED_LINES = 20_000;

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

/** Joins an attachment path, which is relative to the room folder, using the folder's separator. */
function pathInFolder(folder: string, relative: string): string {
  const joined = `${folder.replace(/[\\/]+$/, "")}/${relative}`;
  return folder.includes("\\") ? joined.replaceAll("/", "\\") : joined;
}

function TextView({ text, name, path, lines, actions }: {
  text: string; name: string; path: string; lines?: string | null; actions?: ReactNode;
}) {
  const [source, setSource] = useState(false);
  const [wrap, setWrap] = useState(false);
  const firstHit = useRef<HTMLDivElement>(null);
  const range = lineRange(lines);
  const isMd = /\.(md|markdown|mdx)$/i.test(name);
  const showSource = !isMd || source || !!range;
  const [first, last] = range ?? [];
  // A final newline ends the last line; it does not start another one.
  const rows = useMemo(() => text.replace(/\r?\n$/, "").split("\n"), [text]);
  // A named range needs its rows to highlight and scroll to.
  const plain = !range && rows.length > MAX_NUMBERED_LINES;
  const numberedLines = useMemo(() => {
    if (!showSource || plain) return null;
    return rows.map((line, i) => {
      const n = i + 1;
      const hit = first !== undefined && last !== undefined && n >= first && n <= last;
      return (
        // rules-check: allow ts-12-index-key lines of one file never move
        <div key={i} ref={n === first ? firstHit : undefined} className={hit ? "pv-line hit" : "pv-line"}>
          <span className="pv-no">{n}</span><span className="pv-text">{line}</span>
        </div>
      );
    });
  }, [rows, first, last, showSource, plain]);
  useEffect(() => { firstHit.current?.scrollIntoView({ block: "center" }); }, [first, showSource]);

  return (
    <>
      <div className="pv-tools">
        <span className="pv-path" title={path}>{path}</span>
        <div className="pv-actions">
          {isMd && (
            <div className="seg" role="group" aria-label="View">
              <button type="button" aria-pressed={!showSource} onClick={() => setSource(false)} disabled={!!range}>Preview</button>
              <button type="button" aria-pressed={showSource} onClick={() => setSource(true)}>Source</button>
            </div>
          )}
          {showSource && <button type="button" className="mini-act" aria-pressed={wrap} onClick={() => setWrap(!wrap)}>Wrap</button>}
          <CopyButton text={text} />
          {actions}
        </div>
      </div>
      {showSource
        ? <div className={wrap ? "pv-body pv-code is-wrap" : "pv-body pv-code"} tabIndex={0}>{plain ? <pre>{text}</pre> : numberedLines}</div>
        : <MarkdownPreview name={name} text={text} />}
      <div className="pv-foot">
        {first !== undefined && first <= rows.length && <span>Lines {lines} highlighted</span>}
        {plain && showSource && <span>Line numbers are off above {MAX_NUMBERED_LINES.toLocaleString("en-US")} lines</span>}
        <span>{rows.length} {rows.length === 1 ? "line" : "lines"} · {
          // The backend replaces bytes it cannot decode with U+FFFD.
          text.includes("\uFFFD") ? "Some characters could not be read as UTF-8" : "UTF-8"
        }</span>
      </div>
    </>
  );
}

/** Room keys the viewer by click so even reopening the same file reads a fresh copy. */
export default function FileViewer({ file, local, folder, onClose }: {
  file?: Attachment; local?: FileRef; folder?: string | null; onClose: () => void;
}) {
  const [data, setData] = useState<Loaded | null>(null);
  const [error, setError] = useState<string | null>(null);
  const id = file?.id;
  const localPath = local?.path;
  useEffect(() => {
    if (id === undefined && localPath === undefined) return;
    let active = true;
    const load: Promise<Loaded> = id !== undefined ? hub.file(id) : hub.localFile(localPath ?? "");
    load.then((result) => {
      if (!active) return;
      setError(null);
      setData(result);
    })
      .catch((reason) => { if (active) setError(String(reason)); });
    return () => { active = false; };
  }, [id, localPath]);

  const name = file?.name ?? local?.name ?? "";
  const path = file ? `${file.path}${file.from ? `, ${file.from}` : ""}` : (data?.path ?? localPath ?? "");
  const image = (file?.mime ?? data?.mime ?? "").startsWith("image/");
  const revealPath = file
    ? (folder ? pathInFolder(folder, file.path) : null)
    : (data?.path ?? localPath ?? null);
  const openFolder = (className: string) => revealPath !== null && <OpenFolderButton path={revealPath} className={className} />;
  const loaded = data !== null || error !== null;
  return (
    <>
      <PreviewHead icon={image ? Icon.image(16) : Icon.file(16)} name={name} lines={local?.lines} onClose={onClose} />
      {data?.truncated && <div className="pv-foot">Showing the first 2 MB of this file.</div>}
      {image && data?.data_url ? <ImageStage src={data.data_url} name={name} path={path} actions={openFolder("mini-act")} />
        : data?.text != null ? <TextView text={data.text} path={path} name={name} lines={local?.lines} actions={openFolder("mini-act")} />
        : <>
          <div className="pv-tools">
            <span className="pv-path" title={path}>{path}</span>
            <span className="pv-actions">{openFolder("mini-act")}</span>
          </div>
          <div className="pv-body">
            {error !== null ? <p className="err">{error}</p>
              : <p className="muted">{data ? "This file type can't be previewed." : "Loading…"}</p>}
            {loaded && revealPath !== null && <p>{openFolder("btn btn-sm")}</p>}
          </div>
        </>}
    </>
  );
}
