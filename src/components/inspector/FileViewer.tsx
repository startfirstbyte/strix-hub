import { useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { hub, type Attachment } from "../../lib/api";
import { Icon } from "../../lib/icons";
import type { FileRef } from "../../lib/reply";
import { CopyButton } from "../workspace/markdown/MessageActions";
import { pathInFolder } from "../workspace/preview/filePath";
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
      <TextFooter text={text} lines={lines} first={first} rowCount={rows.length} unnumbered={plain && showSource} />
    </>
  );
}

function TextFooter({ text, lines, first, rowCount, unnumbered }: {
  text: string; lines?: string | null; first?: number; rowCount: number; unnumbered: boolean;
}) {
  return (
    <div className="pv-foot">
      {first !== undefined && first <= rowCount && <span>Lines {lines} highlighted</span>}
      {unnumbered && <span>Line numbers are off above {MAX_NUMBERED_LINES.toLocaleString("en-US")} lines</span>}
      <span>{rowCount} {rowCount === 1 ? "line" : "lines"} · {
        // The backend replaces bytes it cannot decode with U+FFFD.
        text.includes("\uFFFD") ? "Some characters could not be read as UTF-8" : "UTF-8"
      }</span>
    </div>
  );
}

/** Reads the attachment `id`, or else the local file. A late answer for an earlier file is ignored. */
function useFileData(id: number | undefined, localPath: string | undefined) {
  const [data, setData] = useState<Loaded | null>(null);
  const [error, setError] = useState<string | null>(null);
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
  return { data, error };
}

/** Labels and locates the file from the attachment, or else from the local chip and what was read. */
function describeFile(data: Loaded | null, folder: string | null | undefined, file?: Attachment, local?: FileRef) {
  if (file) {
    return {
      name: file.name,
      path: file.from ? `${file.path}, ${file.from}` : file.path,
      mime: file.mime,
      // An attachment path is relative, so it has no place on disk without the room folder.
      diskPath: folder ? pathInFolder(folder, file.path) : null,
    };
  }
  const readPath = data?.path ?? local?.path;
  return { name: local?.name ?? "", path: readPath ?? "", mime: data?.mime ?? "", diskPath: readPath ?? null };
}

function FileMessage({ data, error }: { data: Loaded | null; error: string | null }) {
  if (error !== null) return <p className="err">{error}</p>;
  return <p className="muted">{data ? "This file type can't be previewed." : "Loading…"}</p>;
}

function FileBody({ data, error, image, name, path, diskPath, lines }: {
  data: Loaded | null; error: string | null; image: boolean; name: string; path: string;
  diskPath: string | null; lines?: string | null;
}) {
  const folderButton = diskPath && <OpenFolderButton key={diskPath} path={diskPath} className="mini-act" />;
  if (image && data?.data_url) return <ImageStage src={data.data_url} name={name} path={path} actions={folderButton} />;
  if (data?.text != null) return <TextView text={data.text} path={path} name={name} lines={lines} actions={folderButton} />;
  const loaded = data !== null || error !== null;
  return (
    <>
      <div className="pv-tools">
        <span className="pv-path" title={path}>{path}</span>
        <span className="pv-actions">{folderButton}</span>
      </div>
      <div className="pv-body">
        <FileMessage data={data} error={error} />
        {loaded && diskPath && <p><OpenFolderButton key={diskPath} path={diskPath} className="btn btn-sm" /></p>}
      </div>
    </>
  );
}

/** Room keys the viewer by click so even reopening the same file reads a fresh copy. */
export default function FileViewer({ file, local, folder, onClose }: {
  file?: Attachment; local?: FileRef; folder?: string | null; onClose: () => void;
}) {
  const { data, error } = useFileData(file?.id, local?.path);
  const { name, path, mime, diskPath } = describeFile(data, folder, file, local);
  const image = mime.startsWith("image/");
  return (
    <>
      <PreviewHead icon={image ? Icon.image(16) : Icon.file(16)} name={name} lines={local?.lines} onClose={onClose} />
      {data?.truncated && <div className="pv-foot">Showing the first 2 MB of this file.</div>}
      <FileBody data={data} error={error} image={image} name={name} path={path} diskPath={diskPath} lines={local?.lines} />
    </>
  );
}
