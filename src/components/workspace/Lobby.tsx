import { useRef, useState } from "react";
import { open } from "@tauri-apps/plugin-dialog";
import { hub, type Mode, type RoomInfo } from "../../lib/api";
import { Icon } from "../../lib/icons";

const RECENT_KEY = "strix.recentFolders";

function recentFolders(): string[] {
  try {
    return JSON.parse(localStorage.getItem(RECENT_KEY) ?? "[]");
  } catch {
    return [];
  }
}

function remember(folder: string) {
  try {
    const next = [folder, ...recentFolders().filter((f) => f !== folder)].slice(0, 6);
    localStorage.setItem(RECENT_KEY, JSON.stringify(next));
  } catch {
    /* bộ nhớ trình duyệt có thể không dùng được; bỏ qua */
  }
}

export default function Lobby({ onCreated }: { onCreated: (r: RoomInfo) => void }) {
  const [goal, setGoal] = useState("");
  const [folder, setFolder] = useState<string | null>(recentFolders()[0] ?? null);
  const [mode, setMode] = useState<Mode>("review");
  const [menu, setMenu] = useState(false);
  const [query, setQuery] = useState("");
  const trigger = useRef<HTMLButtonElement>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  function closeMenu() {
    setMenu(false);
    trigger.current?.focus();
  }

  function choose(f: string | null) {
    setFolder(f);
    closeMenu();
  }

  async function pick() {
    setMenu(false);
    const dir = await open({ directory: true, multiple: false, title: "Choose the project folder" });
    if (typeof dir === "string") setFolder(dir);
  }

  async function create() {
    if (!goal.trim()) return;
    setBusy(true);
    setError(null);
    try {
      const r = await hub.createRoom(goal.trim(), folder, mode);
      if (folder) remember(folder);
      setGoal("");
      onCreated(r);
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  }

  const name = (f: string) => f.split(/[\\/]/).filter(Boolean).pop() ?? f;
  const recent = menu ? recentFolders() : [];
  // Tên thư mục là một phần của đường dẫn, nên lọc theo đường dẫn là khớp cả hai.
  const q = query.trim().toLowerCase();
  const matches = recent.filter((f) => f.toLowerCase().includes(q));

  return (
    <section className="lobby">
      <div className="composer-big">
        <h1>What should the agents work on?</h1>
        <div className="composer-box">
          <label htmlFor="goal" className="sr">Task</label>
          <textarea id="goal" placeholder="Describe the task. Agents join after the room is open."
            value={goal} onChange={(e) => setGoal(e.target.value)}
            onKeyDown={(e) => { if (e.key === "Enter" && (e.ctrlKey || e.metaKey)) void create(); }} />
          <div className="row">
            <div style={{ position: "relative" }}>
              <button ref={trigger} className="btn" aria-haspopup="dialog" aria-expanded={menu} onClick={() => { setQuery(""); setMenu(!menu); }}>
                {Icon.folder(18)}{folder ? name(folder) : "Choose folder"}{Icon.chevronDown(14)}
              </button>
              {menu && (
                <div className="menu" role="dialog" aria-label="Project folder" style={{ width: 300 }}
                  onKeyDown={(e) => { if (e.key === "Escape") { e.preventDefault(); closeMenu(); } }}>
                  <input className="field" type="text" autoFocus aria-label="Search recent folders" placeholder="Search recent folders"
                    style={{ padding: "6px 10px", marginBottom: 4 }} value={query} onChange={(e) => setQuery(e.target.value)}
                    onKeyDown={(e) => {
                      // Enter lúc bộ gõ đang ghép chữ không tính là chọn thư mục.
                      if (e.key !== "Enter" || e.nativeEvent.isComposing) return;
                      e.preventDefault();
                      if (matches[0]) choose(matches[0]);
                    }} />
                  {matches.map((f, i) => (
                    <button key={f} className="btn" title={f} style={q && i === 0 ? { background: "var(--sunk)" } : undefined} onClick={() => choose(f)}>
                      <span className="grow" style={{ textAlign: "left", overflow: "hidden", textOverflow: "ellipsis" }}>{name(f)}</span>
                      {f === folder && Icon.check(16)}
                    </button>
                  ))}
                  {matches.length === 0 && (
                    <p className="small muted" role="status" style={{ padding: "6px 12px", margin: 0 }}>
                      {recent.length === 0 ? "No recent folders yet." : "No recent folder matches."}
                    </p>
                  )}
                  <button className="btn" onClick={() => void pick()}>Open folder…</button>
                  {folder && <button className="btn" onClick={() => choose(null)}>No folder</button>}
                </div>
              )}
            </div>
            <div className="seg" role="group" aria-label="Mode">
              <button aria-pressed={mode === "review"} onClick={() => setMode("review")} title="You approve handoffs and risky actions">Review</button>
              <button aria-pressed={mode === "auto"} onClick={() => setMode("auto")} title="Agents act on their own, except risky actions">Auto</button>
            </div>
            <span className="grow" />
            <button className="pri" disabled={busy || !goal.trim()} onClick={() => void create()}>Open room</button>
          </div>
        </div>
        {error && <p className="err small">{error}</p>}
      </div>
    </section>
  );
}
