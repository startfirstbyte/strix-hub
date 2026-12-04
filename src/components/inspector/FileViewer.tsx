import { useEffect, useState } from "react";
import { marked } from "marked";
import { hub, type Attachment } from "../../lib/api";
import { Icon } from "../../lib/icons";

/** Xem file đính kèm: ảnh có zoom, markdown có Preview và Source, chữ thường hiện nguyên văn. */
export default function FileViewer({ file, onClose }: { file: Attachment; onClose: () => void }) {
  const [data, setData] = useState<{ text: string | null; data_url: string | null } | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [source, setSource] = useState(false);
  const [zoom, setZoom] = useState(1);
  useEffect(() => { hub.file(file.id).then(setData).catch((e) => setError(String(e))); }, [file.id]);

  const isMd = /\.(md|markdown)$/i.test(file.name);
  // Markdown do agent viết hiện trong iframe sandbox, không chạy script, không chung origin.
  const html = data?.text && isMd ? marked.parse(data.text, { async: false }) as string : "";
  const doc = `<!doctype html><meta charset="utf-8"><style>body{font:16px/1.7 system-ui,sans-serif;color:#1F2B28;margin:24px;max-width:72ch}pre,code{font-family:ui-monospace,monospace;font-size:14px}pre{background:#E6EBE8;padding:12px;border-radius:8px;overflow:auto}img{max-width:100%}table{border-collapse:collapse}td,th{border:1px solid #C9D2CD;padding:4px 8px}</style>${html}`;

  return (
    <div className="scrim" onClick={onClose}>
      <div className="dialog wide" role="dialog" aria-labelledby="fv" onClick={(e) => e.stopPropagation()} style={{ height: "86vh" }}>
        <div className="row">
          <div className="grow"><h2 id="fv">{file.name}</h2><div className="small muted">{file.path}{file.from ? `, ${file.from}` : ""}</div></div>
          {isMd && (
            <div className="seg" role="group" aria-label="View">
              <button aria-pressed={!source} onClick={() => setSource(false)}>Preview</button>
              <button aria-pressed={source} onClick={() => setSource(true)}>Source</button>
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
        <div style={{ flex: 1, minHeight: 0, overflow: "auto" }}>
          {error && <p className="err">{error}</p>}
          {!data && !error && <p className="muted">Loading…</p>}
          {data?.data_url && file.mime.startsWith("image/") && (
            <img className="viewer-img" src={data.data_url} alt={file.name} style={{ transform: `scale(${zoom})`, transformOrigin: "top center" }} />
          )}
          {data?.data_url && !file.mime.startsWith("image/") && <p className="muted">This file type can't be previewed. Open it from the project folder.</p>}
          {data?.text != null && isMd && !source && (
            <iframe title={file.name} sandbox="" srcDoc={doc} style={{ width: "100%", height: "100%", border: 0, background: "#fff", borderRadius: 8 }} />
          )}
          {data?.text != null && (!isMd || source) && <pre>{data.text}</pre>}
        </div>
      </div>
    </div>
  );
}
