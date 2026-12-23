import { useEffect, useRef, useState, type RefObject } from "react";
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

function parentName(folder: string): string | undefined {
  return folder.split(/[\\/]/).filter(Boolean).at(-2);
}

export default function FolderPicker({
  folder,
  busy,
  onSelect,
  onError,
  invalid,
  describedBy,
  chipRef,
}: {
  folder: string | null;
  busy: boolean;
  onSelect: (folder: string) => void;
  onError: (error: string) => void;
  invalid?: boolean;
  describedBy?: string;
  /** Lets the owner focus the chip. */
  chipRef?: RefObject<HTMLButtonElement | null>;
}) {
  const [menu, setMenu] = useState(false);
  const [query, setQuery] = useState("");
  const folderWrap = useRef<HTMLDivElement>(null);
  const ownTrigger = useRef<HTMLButtonElement>(null);
  const trigger = chipRef ?? ownTrigger;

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
  // Two recent folders can share a name; the parent tells them apart.
  const parent = cleanFolder && recentFolders().some((f) => f !== cleanFolder && folderName(f) === folderName(cleanFolder))
    ? parentName(cleanFolder)
    : undefined;

  return (
    <div className="setup-item" ref={folderWrap}>
      {menu && (
        <div
          className="prov-pop setup-menu setup-folders"
          role="dialog"
          aria-label="Project folder"
          onKeyDown={(e) => {
            if (e.key === "Escape") {
              e.preventDefault();
              closeMenu();
            }
          }}
        >
          <input
            className="field setup-search"
            type="text"
            autoFocus
            aria-label="Search recent folders"
            placeholder="Search recent folders"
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
              className={`prov-line ${q && i === 0 ? "is-first-match" : ""}`}
              title={f}
              aria-pressed={f === cleanFolder}
              onClick={() => choose(f)}
            >
              <span className="prov-line-text">
                <span className="prov-line-name">{folderName(f)}</span>
                <span className="prov-line-sub is-wrap">{f}</span>
              </span>
              {f === cleanFolder && Icon.check(16)}
            </button>
          ))}
          {matches.length === 0 && (
            <p className="small muted" role="status">
              {recent.length === 0 ? "No recent folders yet." : "No recent folder matches."}
            </p>
          )}
          <div className="hr setup-hr" />
          <button type="button" className="prov-line" onClick={() => void pick()}>
            {Icon.folder(16)}
            <span className="small">Browse for a folder…</span>
          </button>
        </div>
      )}
      <button
        ref={trigger}
        type="button"
        className="folder-chip setup-chip"
        title={cleanFolder ?? undefined}
        aria-haspopup="dialog"
        aria-expanded={menu}
        aria-invalid={invalid || undefined}
        aria-describedby={describedBy}
        disabled={busy}
        onClick={() => {
          setQuery("");
          setMenu(!menu);
        }}
      >
        {Icon.folder(18)}
        <span className="cut">{cleanFolder ? folderName(cleanFolder) : "Choose a folder"}</span>
        {parent && <span className="setup-sub cut">{parent}</span>}
        {Icon.chevronDown(14)}
      </button>
    </div>
  );
}
