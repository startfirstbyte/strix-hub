import { useState } from "react";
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
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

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
              <button className="btn" aria-haspopup="menu" aria-expanded={menu} onClick={() => setMenu(!menu)}>
                {Icon.folder(18)}{folder ? name(folder) : "Choose folder"}{Icon.chevronDown(14)}
              </button>
              {menu && (
                <div className="menu" role="menu" style={{ width: 300 }}>
                  {recentFolders().map((f) => (
                    <button key={f} className="btn" role="menuitem" title={f} onClick={() => { setFolder(f); setMenu(false); }}>
                      <span className="grow" style={{ textAlign: "left", overflow: "hidden", textOverflow: "ellipsis" }}>{name(f)}</span>
                      {f === folder && Icon.check(16)}
                    </button>
                  ))}
                  <button className="btn" role="menuitem" onClick={() => void pick()}>Open folder…</button>
                  {folder && <button className="btn" role="menuitem" onClick={() => { setFolder(null); setMenu(false); }}>No folder</button>}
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
