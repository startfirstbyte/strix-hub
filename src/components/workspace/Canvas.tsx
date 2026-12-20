import { useEffect, useEffectEvent, useMemo, useRef, useState } from "react";
import { revealItemInDir } from "@tauri-apps/plugin-opener";
import { canvasUrl, hub, type Canvas as CanvasData, type Member } from "../../lib/api";
import type { CanvasRef } from "../../lib/canvasRef";
import { Icon } from "../../lib/icons";
import { useHubQuery } from "../../stores/hubQueries";
import Artboard, { type CommentDraft } from "./canvas/Artboard";
import BoardFullscreen from "./canvas/BoardFullscreen";
import BoardList from "./canvas/BoardList";
import { groupBoards } from "./canvas/groupBoards";
import { useCanvasViewport, ZOOM_STEP, type Tool } from "./canvas/useCanvasViewport";

type MemberWithLabels = Member & { labels?: { name: string }[] };
const EMPTY_ASK = { open: false, draft: { text: "" } };
/** Below this window width the artboard list starts hidden, so it does not squeeze the canvas. */
const LIST_OPEN_MIN_WIDTH = 1440;

function useSubmission() {
  const inFlight = useRef(false);
  const [pending, setPending] = useState(false);

  async function submit(write: () => Promise<void>) {
    if (inFlight.current) return;
    inFlight.current = true;
    setPending(true);
    try {
      await write();
    } finally {
      inFlight.current = false;
      setPending(false);
    }
  }

  return { pending, submit };
}

/** Select `@mention` for the Ask Designer button in the labeling room: Prioritize the agent labeled Design, then Master, then First Member. */
function askDesignerTarget(members?: Member[]): string {
  const active: readonly MemberWithLabels[] = (members ?? []).filter((m) => m.status !== "removed");
  const byDesign = active.find((m) => m.labels?.some((l) => l.name.trim().toLowerCase() === "design"));
  const chosen = byDesign ?? active.find((m) => m.master) ?? active[0];
  return chosen ? chosen.label : "Claude";
}

/** The canvas on the right chat: each artboard is an iframe sandbox loading through `strixcanvas://`. */
export default function CanvasPanel(props: {
  code: string;
  version: number;
  full: boolean;
  folder: string | null;
  isLabels?: boolean;
  members?: Member[];
  /** An artboard to show: each new object selects it, also when it names the board shown before. */
  reveal?: CanvasRef | null;
  onExpand: () => void;
  onClose: () => void;
}) {
  const { code, folder, reveal } = props;
  const canvas = useHubQuery(["room", code, "canvas"], () => hub.canvas(code), 3000);
  const [page, setPage] = useState<string | null>(null);
  const [view, setView] = useState<"grid" | "one">("grid");
  const [one, setOne] = useState<string | null>(null);
  const [tool, setTool] = useState<Tool>("select");
  const [menu, setMenu] = useState(false);
  const [listOpen, setListOpen] = useState(() => window.innerWidth >= LIST_OPEN_MIN_WIDTH);
  const [draft, setDraft] = useState<CommentDraft | null>(null);
  const [ask, setAsk] = useState(EMPTY_ASK);
  const [flash, setFlash] = useState<{ message: string } | null>(null);
  const commentSubmission = useSubmission();
  const askSubmission = useSubmission();
  const dragRef = useRef<{ x: number; y: number; px: number; py: number } | null>(null);
  // Mirrors `dragRef` for the cursor, which must change even when the pointer does not move.
  const [dragging, setDragging] = useState(false);
  function endDrag() {
    dragRef.current = null;
    setDragging(false);
  }

  const pages = useMemo(() => canvas.data?.pages ?? [], [canvas.data?.pages]);
  const current = pages.find((p) => p.name === page) ?? pages[0];
  const version = canvas.data?.version ?? props.version;
  const available = current?.boards ?? [];
  const boards = view === "one" ? available.filter((b) => b.file === (one ?? available[0]?.file)) : available;

  // Pin the initial page so a newly added page earlier in the list cannot steal selection.
  useEffect(() => {
    // eslint-disable-next-line react-hooks/set-state-in-effect -- pins the first page once the canvas has loaded.
    if (!page && pages[0]) setPage(pages[0].name);
  }, [page, pages]);

  const {
    vp, setVp, areaRef, boardsRef, touchedRef, resetView, live, fullscreen, setFullscreen, fit, focusBoard, zoomBy, groups, sizeOf,
  } = useCanvasViewport(boards, current?.name, view, one, tool);

  function say(msg: string) {
    setFlash({ message: msg });
  }

  useEffect(() => {
    if (!flash) return;
    const timer = window.setTimeout(() => setFlash(null), 2500);
    return () => window.clearTimeout(timer);
  }, [flash]);

  function sendComment() {
    if (!draft || draft.page !== current?.name || !draft.text.trim()) return;
    void commentSubmission.submit(async () => {
      try {
        const { page, file, text, x, y } = draft;
        await hub.canvasComment(code, page, file, text.trim(), `at ${Math.round(x)},${Math.round(y)}`);
        setDraft((latest) => latest === draft ? null : latest);
        say("Comment sent to Designer");
      } catch (e) {
        say(String(e));
      }
    });
  }

  function pickBoard(file: string) {
    setFullscreen(null);
    setOne(file);
    // One view fits the picked board; grid view pans to it.
    if (view === "one") resetView();
    else focusBoard(file);
  }

  function selectPage(name: string) {
    resetView();
    setPage(name);
    setOne(null);
    setDraft(null);
    // The Ask draft now points at the new page, even when the form is hidden.
    if (name !== current?.name) {
      setAsk((latest) => latest.draft.text ? { ...latest, draft: { ...latest.draft } } : latest);
    }
  }

  // The cached list can miss an artboard written a moment ago, so read the canvas again first.
  const reloadCanvas = useEffectEvent(async () => (await canvas.reload()) ? canvas.getData() : null);
  const showBoard = useEffectEvent((ref: CanvasRef, data: CanvasData | null) => {
    if (!data) {
      say("Could not load the canvas");
      return;
    }
    if (!data.pages.some((p) => p.name === ref.page && p.boards.some((b) => b.file === ref.file))) {
      say(`${ref.page}/${ref.file} is not in the canvas`);
      return;
    }
    setFullscreen(null);
    if (ref.page !== current?.name) selectPage(ref.page);
    setOne(ref.file);
    focusBoard(ref.file);
  });
  useEffect(() => {
    if (!reveal) return;
    let stale = false;
    void reloadCanvas().then((data) => {
      if (!stale) showBoard(reveal, data);
    });
    return () => { stale = true; };
  }, [reveal]);

  const askMention = props.isLabels ? askDesignerTarget(props.members) : "Designer";

  function sendAsk() {
    const { draft } = ask;
    const text = draft.text.trim();
    if (!ask.open || !text) return;
    const where = current ? ` [.strix/canvas/${current.name}]` : "";
    void askSubmission.submit(async () => {
      try {
        await hub.say(code, `@${askMention}${where} ${text}`);
        setAsk((latest) => latest.draft === draft ? EMPTY_ASK : latest);
        say(`Sent to ${askMention}`);
      } catch (e) {
        say(String(e));
      }
    });
  }

  // Artboard running Run button: the one being selected (click Select, or select in One mode), default head.
  const target = current?.boards.find((x) => x.file === one) ?? current?.boards[0];
  const scale = vp.s;
  const fsBoard = fullscreen && current ? current.boards.find((x) => x.file === fullscreen) : undefined;

  return (
    <section className="canvas" aria-label="Canvas">
      <div className="canvas-bar">
        <button className="btn icon-btn" aria-pressed={listOpen} aria-label="Artboard list"
          title={listOpen ? "Hide artboard list" : "Show artboard list"} onClick={() => setListOpen(!listOpen)}>
          {Icon.sidebar()}
        </button>
        <div className="canvas-pages">
          <button className="btn" aria-haspopup="menu" aria-expanded={menu} onClick={() => setMenu(!menu)}>
            {current?.name ?? "No pages"}{Icon.chevronDown(14)}
          </button>
          {menu && (
            <div className="menu" role="menu">
              {pages.map((p) => (
                <button key={p.name} className="btn" role="menuitemradio" aria-checked={p.name === current?.name}
                  onClick={() => {
                    selectPage(p.name);
                    setMenu(false);
                  }}>
                  <span>{p.name}</span><span className="small muted">{p.boards.length}</span>
                </button>
              ))}
              <p className="small muted canvas-menu-note">New page: ask the Designer to write into .strix/canvas/&lt;page&gt;/.</p>
            </div>
          )}
        </div>
        <div className="seg" role="group" aria-label="View">
          <button aria-pressed={view === "grid"} onClick={() => { resetView(); setView("grid"); }}>All</button>
          <button aria-pressed={view === "one"} onClick={() => { resetView(); setView("one"); }}>One</button>
        </div>
        {view === "one" && current && (
          <select className="field canvas-select" value={one ?? current.boards[0]?.file ?? ""}
            onChange={(e) => { resetView(); setOne(e.target.value); }} aria-label="Artboard">
            {current.boards.map((b) => <option key={b.file}>{b.file}</option>)}
          </select>
        )}
        <span className="grow" />
        <button className="btn" disabled={!target}
          title={target ? `Run ${target.file}: try it interactively` : "No artboard to run"}
          onClick={() => { if (target) setFullscreen(target.file); }}>
          {Icon.play(16)} Run
        </button>
        {folder && (
          <button className="btn icon-btn" aria-label="Show in folder" title={`${folder}/.strix/canvas`}
            onClick={() => {
              const sep = folder.includes("\\") ? "\\" : "/";
              // The old project might have the original canvas: try the .strix/canvas first, then the canvas/.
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
      <div className="canvas-body">
        {listOpen && current && (
          <BoardList groups={groupBoards(available, (b) => sizeOf(b).w)} selected={target?.file} onPick={pickBoard} />
        )}
        <div className="canvas-area" ref={areaRef}
          style={{ cursor: tool === "pan" ? (dragging ? "grabbing" : "grab") : undefined }}
          onPointerDown={(e) => { if (tool === "pan") { touchedRef.current = true; dragRef.current = { x: e.clientX, y: e.clientY, px: vp.x, py: vp.y }; setDragging(true); (e.target as HTMLElement).setPointerCapture?.(e.pointerId); } }}
          onPointerMove={(e) => { const d = dragRef.current; if (d) setVp((v) => ({ ...v, x: d.px + e.clientX - d.x, y: d.py + e.clientY - d.y })); }}
          onPointerUp={endDrag}
          onPointerCancel={endDrag}>
          {!current ? (
            <div className="empty">
              <p>No designs yet.</p>
              <p className="small">Agents write HTML into <code>.strix/canvas/&lt;page&gt;/&lt;Name&gt;.html</code> in the project folder. Ask the Designer to start.</p>
            </div>
          ) : (
            <div className="boards" ref={boardsRef} style={{ transform: `translate(${vp.x}px, ${vp.y}px) scale(${scale})` }}>
              {groups.map((g) => (
                <div key={g.key} className="board-group">
                  <div className="group-title">{g.title} <span>{g.items.length}</span></div>
                  <div className="board-grid" style={{ gridTemplateColumns: `repeat(${g.columns}, max-content)` }}>
                    {g.items.map((board) => (
                      <Artboard
                        key={board.file}
                        board={board}
                        code={code}
                        page={current.name}
                        version={version}
                        size={sizeOf(board)}
                        scale={scale}
                        tool={tool}
                        live={live[`${current.name}/${board.file}`]}
                        highlighted={view === "grid" && boards.length > 1 && board.file === target?.file}
                        draft={draft}
                        setDraft={setDraft}
                        pending={commentSubmission.pending}
                        onComment={sendComment}
                        onSelect={() => setOne(board.file)}
                        onFullscreen={() => setFullscreen(board.file)}
                      />
                    ))}
                  </div>
                </div>
              ))}
            </div>
          )}
          {fsBoard && current && (
            <BoardFullscreen title={fsBoard.file.replace(/\.html$/i, "")} src={canvasUrl(code, current.name, fsBoard.file, version)}
              size={sizeOf(fsBoard)}
              onClose={() => setFullscreen(null)} />
          )}
          <div className="toolbar" onPointerDown={(e) => e.stopPropagation()}>
            <button className="btn icon-btn" aria-pressed={tool === "select"} aria-label="Select" title="Select: click an artboard to pick it for Run" onClick={() => setTool("select")}>{Icon.select()}</button>
            <button className="btn icon-btn" aria-pressed={tool === "pan"} aria-label="Pan" title="Pan" onClick={() => setTool("pan")}>{Icon.hand()}</button>
            <button className="btn icon-btn" aria-pressed={tool === "comment"} aria-label="Comment" title="Comment" onClick={() => setTool("comment")}>{Icon.comment()}</button>
            <button className="btn icon-btn" aria-label="Fit to view" title="Fit to view (Shift+1)" onClick={fit}>{Icon.target()}</button>
            <span className="toolbar-sep" />
            {ask.open ? (
              <form className="row" onSubmit={(e) => { e.preventDefault(); sendAsk(); }}>
                <input className="field canvas-ask" autoFocus value={ask.draft.text}
                  onChange={(e) => setAsk({ open: true, draft: { text: e.target.value } })}
                  placeholder={props.isLabels ? `Ask ${askMention}` : "Ask the Designer"}
                  onKeyDown={(e) => { if (e.key === "Escape") setAsk((latest) => ({ ...latest, open: false })); }} />
                <button className="pri" disabled={askSubmission.pending || !ask.draft.text.trim()}>Send</button>
              </form>
            ) : (
              <button className="btn canvas-ask-open" onClick={() => setAsk((latest) => ({ ...latest, open: true }))}>Ask Designer</button>
            )}
          </div>
          <div className="zoom" onPointerDown={(e) => e.stopPropagation()}>
            <button className="btn icon-btn" aria-label="Zoom out" title="Zoom out (Ctrl -)" onClick={() => zoomBy(1 / ZOOM_STEP)}>{Icon.minus(16)}</button>
            <button className="btn canvas-zoom" aria-label="Fit to view" title="Fit to view (Ctrl+0)" onClick={fit}>{Math.round(vp.s * 100)}%</button>
            <button className="btn icon-btn" aria-label="Zoom in" title="Zoom in (Ctrl +)" onClick={() => zoomBy(ZOOM_STEP)}>{Icon.plus(16)}</button>
          </div>
          {flash && <div className="event canvas-flash">{flash.message}</div>}
        </div>
      </div>
    </section>
  );
}
