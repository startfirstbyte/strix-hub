import { useEffect, useRef, useState, type KeyboardEvent } from "react";
import { hub, type ProjectFile, type ProjectFiles } from "../../../lib/api";
import { Icon } from "../../../lib/icons";
import { MAX_ATTACHMENT_BYTES } from "./useAttachments";

export function useProjectFiles(code: string, dir: string, q: string, ignored: boolean, enabled: boolean) {
  const key = JSON.stringify([code, dir, q, ignored]);
  const [response, setResponse] = useState<{ key: string; data?: ProjectFiles; error?: string }>();
  useEffect(() => {
    if (!enabled) return;
    let current = true;
    const timer = setTimeout(() => {
      hub.projectFiles(code, dir, q, ignored).then(
        data => { if (current) setResponse({ key, data }); },
        error => { if (current) setResponse({ key, error: String(error) }); },
      );
    }, q ? 160 : 0);
    return () => { current = false; clearTimeout(timer); };
  }, [code, dir, q, ignored, enabled, key]);
  return enabled && response?.key === key ? response : null;
}

export function SensitiveFileDialog({
  files, onClose, onConfirm,
}: { files: ProjectFile[]; onClose: () => void; onConfirm: () => void }) {
  const dialog = useRef<HTMLDialogElement>(null);
  const cancel = useRef<HTMLButtonElement>(null);
  useEffect(() => { dialog.current?.showModal(); cancel.current?.focus(); }, []);
  return (
    <dialog ref={dialog} className="project-picker" onCancel={onClose} aria-labelledby="sensitive-files-title">
      <h2 id="sensitive-files-title">Link sensitive {files.length === 1 ? "file" : "files"}?</h2>
      <p>Agents in this room can read these files from the project folder. They may contain credentials.</p>
      <ul>{files.map(file => <li key={file.path}><code>{file.path}</code></li>)}</ul>
      <div className="project-picker-footer">
        <button type="button" className="btn" ref={cancel} onClick={onClose}>Cancel</button>
        <button type="button" className="pri" onClick={onConfirm}>Link files</button>
      </div>
    </dialog>
  );
}

/** The one remark a row shows; the size limit comes first because it blocks the pick. */
function fileNote(file: ProjectFile, tooLarge: boolean) {
  if (tooLarge) return "Exceeds 25 MB";
  if (file.sensitive) return "Sensitive";
  if (file.ignored) return "Ignored";
  return "";
}

/** The folder an arrow key opens from a row: Right enters the focused folder, Left goes up. Null for neither. */
function folderForKey(key: string, row: HTMLButtonElement | undefined, dir: string): string | null {
  if (key === "ArrowRight") return row?.dataset.folder ?? null;
  if (key === "ArrowLeft" && row && dir) return dir.split("/").slice(0, -1).join("/");
  return null;
}

/** The open folder as a path back to the project root. */
function Breadcrumb({ dir, onMove }: { dir: string; onMove: (path: string) => void }) {
  const folders = dir ? dir.split("/") : [];
  return (
    <div className="project-picker-breadcrumb" aria-label="Current folder">
      <button type="button" onClick={() => onMove("")} aria-current={folders.length ? undefined : "location"}>Project</button>
      {folders.map((folder, index) => (
        // rules-check: allow ts-12-index-key a crumb is identified by its depth in the path
        <span key={index} className="project-picker-crumb">
          {Icon.chevronRight(13)}
          <button type="button" aria-current={index === folders.length - 1 ? "location" : undefined}
            onClick={() => onMove(folders.slice(0, index + 1).join("/"))}>{folder}</button>
        </span>
      ))}
    </div>
  );
}

export default function ProjectPicker({
  code, onClose, onAdd,
}: { code: string; onClose: () => void; onAdd: (files: ProjectFile[]) => void }) {
  const dialog = useRef<HTMLDialogElement>(null);
  const search = useRef<HTMLInputElement>(null);
  const [dir, setDir] = useState("");
  const [query, setQuery] = useState("");
  const [ignored, setIgnored] = useState(false);
  const [selected, setSelected] = useState<Map<string, ProjectFile>>(() => new Map());
  const response = useProjectFiles(code, dir, query.trim(), ignored, true);
  const entries = response?.data?.entries ?? [];
  useEffect(() => { dialog.current?.showModal(); search.current?.focus(); }, []);

  function moveTo(path: string) {
    setDir(path);
    setQuery("");
    search.current?.focus();
  }

  function pick(file: ProjectFile) {
    if (file.dir) {
      moveTo(file.path);
      return;
    }
    if ((file.bytes ?? 0) > MAX_ATTACHMENT_BYTES) return;
    setSelected(previous => {
      const next = new Map(previous);
      if (next.has(file.path)) next.delete(file.path);
      else next.set(file.path, file);
      return next;
    });
  }

  function handleKeys(event: KeyboardEvent<HTMLDialogElement>) {
    if (event.nativeEvent.isComposing) return;
    if ((event.ctrlKey || event.metaKey) && event.key === "Enter" && selected.size) {
      event.preventDefault();
      onAdd([...selected.values()]);
      return;
    }
    const rows = [...(dialog.current?.querySelectorAll<HTMLButtonElement>("[data-project-row]:not(:disabled)") ?? [])];
    const active = rows.findIndex(row => row === event.target);
    if (event.key === "ArrowDown" || event.key === "ArrowUp") {
      event.preventDefault();
      rows[Math.max(0, Math.min(rows.length - 1, active + (event.key === "ArrowDown" ? 1 : -1)))]?.focus();
      return;
    }
    const folder = folderForKey(event.key, rows[active], dir);
    if (folder === null) return;
    event.preventDefault();
    moveTo(folder);
  }

  function renderEntry(file: ProjectFile) {
    const tooLarge = (file.bytes ?? 0) > MAX_ATTACHMENT_BYTES;
    const selectedRow = !file.dir && selected.has(file.path);
    const note = fileNote(file, tooLarge);
    return (
      <button key={file.path} type="button" className="project-picker-row" data-project-row
        data-folder={file.dir ? file.path : undefined}
        aria-pressed={file.dir ? undefined : selectedRow}
        disabled={tooLarge} onClick={() => pick(file)}>
        {file.dir ? <span className="project-picker-indent" aria-hidden="true" /> : (
          <span className="project-picker-check" aria-hidden="true">{selectedRow && Icon.check(13)}</span>
        )}
        {file.dir ? Icon.folder(16) : Icon.file(16)}
        <span className="project-file-name" title={file.path}>{file.name}</span>
        {note && <small>{note}</small>}
        {file.dir && <span className="project-picker-open" aria-hidden="true">{Icon.chevronRight(15)}</span>}
      </button>
    );
  }

  return (
    <dialog ref={dialog} className="project-picker" aria-labelledby="project-picker-title"
      onCancel={onClose} onKeyDown={handleKeys}>
      <div className="project-picker-heading">
        <h2 id="project-picker-title">Add from project folder</h2>
        <button type="button" className="btn icon-btn-sm" onClick={onClose} aria-label="Close">{Icon.x(18)}</button>
      </div>
      <div className="project-picker-searchbar">
        <label className="project-picker-search">
          {Icon.search(17)}
          <input ref={search} type="search" aria-label="Search project files" placeholder="Search all files" title="↑ ↓ move · Space select · → open folder · ← up · Ctrl Enter add · Esc close"
            value={query} onChange={event => setQuery(event.target.value)} />
        </label>
        <details className="project-picker-more">
          <summary className="btn icon-btn-sm" aria-label="More options">{Icon.more(18)}</summary>
          <label className="menu project-picker-menu">
            <span>Show ignored files</span>
            <input type="checkbox" role="switch" checked={ignored} onChange={event => setIgnored(event.target.checked)} />
          </label>
        </details>
      </div>
      <Breadcrumb dir={dir} onMove={moveTo} />
      {response?.data?.truncated && <p role="status">Showing the first 200 results. Narrow your search by filename or path.</p>}
      <div className="project-picker-results" aria-busy={!response}>
        {!response && <p role="status">Loading files…</p>}
        {response?.error && <p role="alert" className="err">{response.error}</p>}
        {entries.map(renderEntry)}
        {response?.data && entries.length === 0 && <p role="status">No files found.{!ignored && " Ignored files are hidden."}</p>}
      </div>
      <div className="project-picker-footer">
        <span role="status"><b>{selected.size} selected</b></span>
        <button type="button" className="pri" disabled={!selected.size} onClick={() => onAdd([...selected.values()])}>Add files</button>
      </div>
    </dialog>
  );
}
