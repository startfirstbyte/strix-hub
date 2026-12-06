import { useEffect, useRef, useState } from "react";
import { revealItemInDir } from "@tauri-apps/plugin-opener";
import { canvasUrl, hub, type Canvas, type RoomInfo } from "../../lib/api";
import { Icon } from "../../lib/icons";
import { usePoll } from "../../stores/poll";

type Tool = "select" | "pan" | "comment";

/** Bảng canvas bên phải chat: mỗi artboard là một iframe sandbox nạp qua `strixcanvas://`. */
export default function CanvasPanel(props: { code: string; version: number; full: boolean; onExpand: () => void; onClose: () => void }) {
  const { code } = props;
  const canvas = usePoll<Canvas>(() => hub.canvas(code), 3000, [code]);
  const room = usePoll<{ room: RoomInfo }>(() => hub.room(code), 30000, [code]);
  const [page, setPage] = useState<string | null>(null);
  const [view, setView] = useState<"grid" | "one">("grid");
  const [one, setOne] = useState<string | null>(null);
  const [tool, setTool] = useState<Tool>("select");
  const [zoom, setZoom] = useState(90);
  const [pan, setPan] = useState({ x: 0, y: 0 });
  const [menu, setMenu] = useState(false);
  const [draft, setDraft] = useState<{ file: string; x: number; y: number } | null>(null);
  const [note, setNote] = useState("");
  const [ask, setAsk] = useState(false);
  const [askText, setAskText] = useState("");
  const [flash, setFlash] = useState<string | null>(null);
  const drag = useRef<{ x: number; y: number; px: number; py: number } | null>(null);

  const pages = canvas.data?.pages ?? [];
  const current = pages.find((p) => p.name === page) ?? pages[0];
  const version = canvas.data?.version ?? props.version;
  const boards = current ? (view === "one" ? current.boards.filter((b) => b.file === (one ?? current.boards[0]?.file)) : current.boards) : [];

  useEffect(() => {
    if (!page && pages[0]) setPage(pages[0].name);
  }, [page, pages]);

  // Shift+1: về artboard đầu tiên, zoom mặc định.
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.shiftKey && (e.key === "!" || e.code === "Digit1")) fit();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, []);

  function fit() {
    setZoom(90);
    setPan({ x: 0, y: 0 });
  }

  function say(msg: string) {
    setFlash(msg);
    window.setTimeout(() => setFlash(null), 2500);
  }

  async function sendComment() {
    if (!draft || !current || !note.trim()) return;
    try {
      await hub.canvasComment(code, current.name, draft.file, note.trim(), `at ${Math.round(draft.x)},${Math.round(draft.y)}`);
      say("Comment sent to Designer");
      setDraft(null);
      setNote("");
    } catch (e) {
      say(String(e));
    }
  }

  async function sendAsk() {
    if (!askText.trim()) return;
    const where = current ? ` [.strix/canvas/${current.name}]` : "";
    try {
      await hub.say(code, `@Designer${where} ${askText.trim()}`);
      say("Sent to Designer");
      setAsk(false);
      setAskText("");
    } catch (e) {
      say(String(e));
    }
  }

  const folder = room.data?.room.folder;
  const scale = zoom / 100;

  return (
    <section className="canvas" aria-label="Canvas">
      <div className="canvas-bar">
        <div style={{ position: "relative" }}>
          <button className="btn" aria-haspopup="menu" aria-expanded={menu} onClick={() => setMenu(!menu)} style={{ fontWeight: 500 }}>
            {current?.name ?? "No pages"}{Icon.chevronDown(14)}
          </button>
          {menu && (
            <div className="menu" role="menu">
              {pages.map((p) => (
                <button key={p.name} className="btn" role="menuitemradio" aria-checked={p.name === current?.name}
                  onClick={() => { setPage(p.name); setOne(null); setMenu(false); fit(); }}>
                  <span>{p.name}</span><span className="small muted">{p.boards.length}</span>
                </button>
              ))}
              <p className="small muted" style={{ padding: "6px 12px", margin: 0 }}>New page: ask the Designer to write into .strix/canvas/&lt;page&gt;/.</p>
            </div>
          )}
        </div>
        <div className="seg" role="group" aria-label="View">
          <button aria-pressed={view === "grid"} onClick={() => setView("grid")}>All</button>
          <button aria-pressed={view === "one"} onClick={() => setView("one")}>One</button>
        </div>
        {view === "one" && current && (
          <select className="field" style={{ width: "auto", padding: "6px 10px" }} value={one ?? current.boards[0]?.file ?? ""}
            onChange={(e) => setOne(e.target.value)} aria-label="Artboard">
            {current.boards.map((b) => <option key={b.file}>{b.file}</option>)}
          </select>
        )}
        <span className="grow" />
        {folder && (
          <button className="btn icon-btn" aria-label="Show in folder" title={`${folder}/.strix/canvas`}
            onClick={() => {
              const sep = folder.includes("\\") ? "\\" : "/";
              // Dự án cũ có thể còn canvas/ ở gốc: thử .strix/canvas trước, rồi canvas/.
              void revealItemInDir(`${folder}${sep}.strix${sep}canvas`)
                .catch(() => revealItemInDir(`${folder}${sep}canvas`))
                .catch((e) => say(String(e)));
            }}>
            {Icon.folder()}
          </button>
        )}
        <button className="btn icon-btn" aria-pressed={props.full} aria-label={props.full ? "Show chat" : "Expand canvas"}
          title={props.full ? "Show chat" : "Expand canvas"} onClick={props.onExpand}>{Icon.expand()}</button>
        <button className="btn icon-btn" aria-label="Close canvas" title="Close canvas" onClick={props.onClose}>{Icon.x()}</button>
      </div>
      <div className="canvas-area"
        style={{ cursor: tool === "pan" ? (drag.current ? "grabbing" : "grab") : undefined }}
        onWheel={(e) => { if (e.ctrlKey) { e.preventDefault(); setZoom((z) => Math.max(30, Math.min(200, z - Math.sign(e.deltaY) * 10))); } else { setPan((p) => ({ x: p.x - e.deltaX, y: p.y - e.deltaY })); } }}
        onPointerDown={(e) => { if (tool === "pan") { drag.current = { x: e.clientX, y: e.clientY, px: pan.x, py: pan.y }; (e.target as HTMLElement).setPointerCapture?.(e.pointerId); } }}
        onPointerMove={(e) => { const d = drag.current; if (d) setPan({ x: d.px + e.clientX - d.x, y: d.py + e.clientY - d.y }); }}
        onPointerUp={() => { drag.current = null; }}>
        {pages.length === 0 ? (
          <div className="empty">
            <p>No designs yet.</p>
            <p className="small">Agents write HTML into <code>.strix/canvas/&lt;page&gt;/&lt;Name&gt;.html</code> in the project folder. Ask the Designer to start.</p>
          </div>
        ) : (
          <div className="boards" style={{ transform: `translate(${pan.x}px, ${pan.y}px) scale(${scale})` }}>
            {boards.map((b) => (
              <div key={b.file}>
                <div className="board-label"><b>{b.file.replace(/\.html$/i, "")}</b> {new Date(b.modified * 1000).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" })}</div>
                <div className="board-wrap">
                  <iframe className="board" title={b.file} sandbox="allow-scripts"
                    src={canvasUrl(code, current!.name, b.file, version)} />
                  {tool !== "select" && (
                    <div className="shield" style={{ cursor: tool === "pan" ? "inherit" : "crosshair" }}
                      onClick={(e) => {
                        if (tool !== "comment") return;
                        const r = e.currentTarget.getBoundingClientRect();
                        setDraft({ file: b.file, x: (e.clientX - r.left) / scale, y: (e.clientY - r.top) / scale });
                      }} />
                  )}
                  {draft?.file === b.file && (
                    <form className="dialog" style={{ position: "absolute", left: draft.x + 12, top: draft.y, width: 280, padding: 12, boxShadow: "0 8px 24px rgba(31,43,40,.2)", zIndex: 2 }}
                      onSubmit={(e) => { e.preventDefault(); void sendComment(); }}
                      onPointerDown={(e) => e.stopPropagation()}>
                      <div className="small muted">{b.file}, at {Math.round(draft.x)},{Math.round(draft.y)}</div>
                      <textarea className="field" rows={3} autoFocus value={note} onChange={(e) => setNote(e.target.value)} placeholder="What should change here?" />
                      <div className="row"><span className="grow" />
                        <button type="button" className="btn" onClick={() => setDraft(null)}>Cancel</button>
                        <button className="pri" disabled={!note.trim()}>Send to Designer</button>
                      </div>
                    </form>
                  )}
                </div>
              </div>
            ))}
          </div>
        )}
        <div className="toolbar" onPointerDown={(e) => e.stopPropagation()}>
          <button className="btn icon-btn" aria-pressed={tool === "select"} aria-label="Select" title="Select: use the design" onClick={() => setTool("select")}>{Icon.select()}</button>
          <button className="btn icon-btn" aria-pressed={tool === "pan"} aria-label="Pan" title="Pan" onClick={() => setTool("pan")}>{Icon.hand()}</button>
          <button className="btn icon-btn" aria-pressed={tool === "comment"} aria-label="Comment" title="Comment" onClick={() => setTool("comment")}>{Icon.comment()}</button>
          <button className="btn icon-btn" aria-label="Back to artboards" title="Back to artboards (Shift+1)" onClick={fit}>{Icon.target()}</button>
          <span style={{ width: 1, height: 24, background: "var(--line)", margin: "0 4px" }} />
          {ask ? (
            <form className="row" onSubmit={(e) => { e.preventDefault(); void sendAsk(); }}>
              <input className="field" autoFocus style={{ width: 260, padding: "6px 10px" }} value={askText}
                onChange={(e) => setAskText(e.target.value)} placeholder="Ask the Designer" onKeyDown={(e) => { if (e.key === "Escape") setAsk(false); }} />
              <button className="pri" disabled={!askText.trim()}>Send</button>
            </form>
          ) : (
            <button className="btn" style={{ background: "var(--sunk)" }} onClick={() => setAsk(true)}>Ask Designer</button>
          )}
        </div>
        <div className="zoom" onPointerDown={(e) => e.stopPropagation()}>
          <button className="btn icon-btn" aria-label="Zoom out" onClick={() => setZoom((z) => Math.max(30, z - 10))}>{Icon.minus(16)}</button>
          <span className="small" style={{ minWidth: 44, textAlign: "center" }}>{zoom}%</span>
          <button className="btn icon-btn" aria-label="Zoom in" onClick={() => setZoom((z) => Math.min(200, z + 10))}>{Icon.plus(16)}</button>
        </div>
        {flash && <div className="event" style={{ position: "absolute", left: 16, bottom: 20, background: "var(--surface)", padding: "4px 10px", borderRadius: 8 }}>{flash}</div>}
      </div>
    </section>
  );
}
