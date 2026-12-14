import { useEffect, useRef, useState } from "react";
import { open } from "@tauri-apps/plugin-dialog";
import { Icon } from "../../../lib/icons";

const RECENT_KEY = "strix.recentFolders";

export function recentFolders(): string[] {
  try {
    const parsed = JSON.parse(localStorage.getItem(RECENT_KEY) ?? "[]");
    return Array.isArray(parsed)
      ? parsed.filter((x): x is string => typeof x === "string" && x.trim().length > 0)
      : [];
  } catch {
    return [];
  }
}

export function rememberFolder(folder: string) {
  try {
    const next = [folder, ...recentFolders().filter((f) => f !== folder)].slice(0, 6);
    localStorage.setItem(RECENT_KEY, JSON.stringify(next));
  } catch {
    /* browser memory may not be used; ignore */
  }
}

function folderName(folder: string): string {
  return folder.split(/[\\/]/).filter(Boolean).pop() ?? folder;
}

export default function FolderPicker({
  folder,
  busy,
  onSelect,
  onError,
}: {
  folder: string | null;
  busy: boolean;
  onSelect: (folder: string) => void;
  onError: (error: string | null) => void;
}) {
  const [menu, setMenu] = useState(false);
  const [query, setQuery] = useState("");
  const folderWrap = useRef<HTMLDivElement>(null);
  const trigger = useRef<HTMLButtonElement>(null);

  useEffect(() => {
    if (!menu) return;
    function onMouseDown(e: MouseEvent) {
      if (folderWrap.current && !folderWrap.current.contains(e.target as Node)) {
        setMenu(false);
      }
    }
    document.addEventListener("mousedown", onMouseDown);
    return () => document.removeEventListener("mousedown", onMouseDown);
  }, [menu]);

  function closeMenu() {
    setMenu(false);
    trigger.current?.focus();
  }

  function choose(f: string) {
    onSelect(f);
    closeMenu();
  }

  async function pick() {
    setMenu(false);
    try {
      const dir = await open({ directory: true, multiple: false, title: "Choose the project folder" });
      if (typeof dir === "string") onSelect(dir);
    } catch (e) {
      onError(String(e));
    }
  }

  const recent = menu ? recentFolders() : [];
  const q = query.trim().toLowerCase();
  const matches = recent.filter((f) => f.toLowerCase().includes(q));
  const cleanFolder = folder?.trim() || null;

  return (
    <div>
      <div className="legend">Project folder</div>
      <div ref={folderWrap} style={{ position: "relative" }}>
        <button
          ref={trigger}
          type="button"
          className="folder-btn"
          aria-haspopup="dialog"
          aria-expanded={menu}
          disabled={busy}
          onClick={() => {
            setQuery("");
            setMenu(!menu);
          }}
        >
          {Icon.folder(20)}
          {cleanFolder ? (
            <>
              <span style={{ fontWeight: 500 }}>{folderName(cleanFolder)}</span>
              <span className="mono muted grow cut">{cleanFolder}</span>
              <span className="small muted">Change</span>
            </>
          ) : (
            <>
              <span className="muted grow">Choose a project folder…</span>
              <span className="small muted">Browse</span>
            </>
          )}
        </button>
        {menu && (
          <div
            className="menu"
            role="dialog"
            aria-label="Project folder"
            style={{ width: 320, top: 50 }}
            onKeyDown={(e) => {
              if (e.key === "Escape") {
                e.preventDefault();
                closeMenu();
              }
            }}
          >
            <input
              className="field"
              type="text"
              autoFocus
              aria-label="Search recent folders"
              placeholder="Search recent folders"
              style={{ padding: "6px 10px", marginBottom: 4 }}
              value={query}
              onChange={(e) => setQuery(e.target.value)}
              onKeyDown={(e) => {
                if (e.key !== "Enter" || e.nativeEvent.isComposing) return;
                e.preventDefault();
                if (matches[0]) choose(matches[0]);
              }}
            />
            {matches.map((f, i) => (
              <button
                key={f}
                type="button"
                className="btn"
                title={f}
                style={q && i === 0 ? { background: "var(--sunk)" } : undefined}
                onClick={() => choose(f)}
              >
                <span className="grow" style={{ textAlign: "left", overflow: "hidden", textOverflow: "ellipsis" }}>
                  {folderName(f)}
                </span>
                {f === cleanFolder && Icon.check(16)}
              </button>
            ))}
            {matches.length === 0 && (
              <p className="small muted" role="status" style={{ padding: "6px 12px", margin: 0 }}>
                {recent.length === 0 ? "No recent folders yet." : "No recent folder matches."}
              </p>
            )}
            <button type="button" className="btn" onClick={() => void pick()}>
              Open folder…
            </button>
          </div>
        )}
      </div>
      {!cleanFolder && (
        <p className="small muted" style={{ margin: "6px 0 0" }}>
          Choose a project folder to open a room.
        </p>
      )}
    </div>
  );
}
