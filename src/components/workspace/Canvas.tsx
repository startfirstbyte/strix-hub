import { useCallback, useEffect, useLayoutEffect, useRef, useState } from "react";
import { revealItemInDir } from "@tauri-apps/plugin-opener";
import { canvasUrl, hub, type Member } from "../../lib/api";
import { Icon } from "../../lib/icons";
import { useHubQuery } from "../../stores/hubQueries";

type Tool = "select" | "pan" | "comment";

/** The size of the artboard when the agent doesn't declare `<meta name="strix:size">`: guess the file name. */
const MOBILE_NAME = /(^|[^a-z])(mobile|phone|iphone|android|ios)([^a-z]|$)/i;
const DESKTOP = { w: 1440, h: 900 };
const MOBILE = { w: 390, h: 844 };
// Separate camelCase/PascalCase ("LoginMobile" -> "Mobile Login") before searching for the keyword.
const defaultSize = (file: string) => (MOBILE_NAME.test(file.replace(/([a-z])([A-Z])/g, "$1 $2")) ? MOBILE : DESKTOP);

type Kind = "Desktop" | "Tablet" | "Mobile";
const KINDS: Kind[] = ["Desktop", "Tablet", "Mobile"];
const kindOf = (w: number): Kind => (w <= 600 ? "Mobile" : w <= 1100 ? "Tablet" : "Desktop");
const MIN_SCALE = 0.05;
const MAX_SCALE = 4;
/** Every time you press a button or a +/- key, you change the ratio. */
const ZOOM_STEP = 1.25;
/** Leave room for the floating toolbar at the bottom when fit. */
const FIT_BOTTOM = 64;
/** The canvas area is so narrow that the zoom cluster is on the toolbar (see styles.css), leaving both. */
const ZOOM_STACK_WIDTH = 680;
const FIT_BOTTOM_STACKED = 128;

/** Limit self-measured heights, avoid content using vh units as a perpetual iframe. */
const MAX_AUTO_H = 4000;

const clampScale = (s: number) => Math.max(MIN_SCALE, Math.min(MAX_SCALE, s));

type MemberWithLabels = Member & { labels?: { name: string }[] };
type CommentDraft = { page: string; file: string; x: number; y: number; text: string };
const EMPTY_ASK = { open: false, draft: { text: "" } };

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
  onExpand: () => void;
  onClose: () => void;
}) {
  const { code, folder } = props;
  const canvas = useHubQuery(["room", code, "canvas"], () => hub.canvas(code), 3000);
  const [page, setPage] = useState<string | null>(null);
  const [view, setView] = useState<"grid" | "one">("grid");
  const [one, setOne] = useState<string | null>(null);
  const [tool, setTool] = useState<Tool>("select");
  // Looking angle: s = ratio (1 = 100%), (x, y) = movement of the artboard layer in the canvas area.
  const [vp, setVp] = useState({ s: 1, x: 0, y: 0 });
  const areaRef = useRef<HTMLDivElement>(null);
  const boardsRef = useRef<HTMLDivElement>(null);
  // true when users self-zoom/pan: stop self-fit until they click the fit button or change the page/artboard.
  const touched = useRef(false);
  // The artboard is in Play mode. The default artboard is for viewing only: the iframe
  // does not accept mouse/keyboard so it must always be pushed, scratched, pulled and controlled canvas.
  // The static (no script) page has a full-screen view button; the script/handler page has a Play button.
  const [live, setLive] = useState<Record<string, boolean>>({});
  const [fullscreen, setFullscreen] = useState<string | null>(null);
  const fullscreenRef = useRef(false);
  fullscreenRef.current = fullscreen !== null;
  // Content height is self-declared by the iframe (when the agent does not declare strix:size), followed by "page/file".
  const [auto, setAuto] = useState<Record<string, number>>({});
  const [menu, setMenu] = useState(false);
  const [draft, setDraft] = useState<CommentDraft | null>(null);
  const [ask, setAsk] = useState(EMPTY_ASK);
  const [flash, setFlash] = useState<{ message: string } | null>(null);
  const commentSubmission = useSubmission();
  const askSubmission = useSubmission();
  const drag = useRef<{ x: number; y: number; px: number; py: number } | null>(null);

  const pages = canvas.data?.pages ?? [];
  const current = pages.find((p) => p.name === page) ?? pages[0];
  const version = canvas.data?.version ?? props.version;
  const boards = current ? (view === "one" ? current.boards.filter((b) => b.file === (one ?? current.boards[0]?.file)) : current.boards) : [];

  useEffect(() => {
    if (!page && pages[0]) setPage(pages[0].name);
  }, [page, pages]);

  /** Extend so that the entire artboard appears to be narrowing the canvas area (not oversizing 100%). */
  const fit = useCallback(() => {
    const area = areaRef.current;
    const layer = boardsRef.current;
    if (!area || !layer) return;
    const aw = area.clientWidth;
    const ah = area.clientHeight - (aw <= ZOOM_STACK_WIDTH ? FIT_BOTTOM_STACKED : FIT_BOTTOM);
    const bw = layer.offsetWidth;
    const bh = layer.offsetHeight;
    if (aw <= 0 || ah <= 0 || !bw || !bh) return;
    const s = Math.max(MIN_SCALE, Math.min(1, aw / bw, ah / bh));
    touched.current = false;
    setVp({ s, x: (aw - bw * s) / 2, y: Math.max(0, (ah - bh * s) / 2) });
  }, []);

  /** Zoom by button/key: around the center of the canvas. */
  const zoomBy = useCallback((factor: number) => {
    const area = areaRef.current;
    if (!area) return;
    touched.current = true;
    setVp((v) => zoomAt(v, v.s * factor, area.clientWidth / 2, area.clientHeight / 2));
  }, []);

  /** Zoom by wheel/pinch: around the point (cx, cy) calculated by canvas area. */
  const wheelZoom = useCallback((deltaY: number, cx: number, cy: number) => {
    touched.current = true;
    // The mouse scroll + Ctrl sends each node ±100; the two-fingered touchpad sends many
    // small events (several units), so a larger coefficient is needed to see the finger zoom.
    // Continuous deltaY (no jump threshold): ~1% per unit, maximum ~16% per event.
    const step = Math.max(-0.15, Math.min(0.15, -deltaY * 0.01));
    setVp((v) => zoomAt(v, v.s * Math.exp(step), cx, cy));
  }, []);

  /** Ctrl/Cmd + `+`, `-`, `0`: release, record, fit. Returns true if the key has been processed. */
  const zoomKey = useCallback((key: string) => {
    if (key === "=" || key === "+") zoomBy(ZOOM_STEP);
    else if (key === "-" || key === "_") zoomBy(1 / ZOOM_STEP);
    else if (key === "0") fit();
    else return false;
    return true;
  }, [zoomBy, fit]);

  // Shift+1: reset; Ctrl/Cmd + `+`/`-`/`0`: zoom instead of zooming the entire page of the webview.
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        setFullscreen(null);
        return;
      }
      if (fullscreenRef.current) return;
      const t = e.target as HTMLElement | null;
      if (t && (t.isContentEditable || /^(INPUT|TEXTAREA|SELECT)$/.test(t.tagName))) return;
      if ((e.ctrlKey || e.metaKey) && !e.altKey && zoomKey(e.key)) {
        e.preventDefault();
        return;
      }
      if (e.shiftKey && (e.key === "!" || e.code === "Digit1")) fit();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [fit, zoomKey]);

  // Signature artboards (name + size, not including timing) only fit back when the layout changes, not every poll.
  // The size of the report is used as a whole; otherwise, the size is assumed by name, only higher if the content is longer.
  const sizeOf = (b: { file: string; width: number | null; height: number | null }) => {
    if (b.width && b.height) return { w: b.width, h: b.height };
    const base = defaultSize(b.file);
    return { w: base.w, h: Math.max(base.h, auto[`${current?.name}/${b.file}`] ?? 0) };
  };
  // Artboard tables by screen type (Desktop/Tablet/Mobile), each group arranging the grid near the square.
  const groups = KINDS.map((kind) => ({ kind, items: boards.filter((b) => kindOf(sizeOf(b).w) === kind) })).filter((g) => g.items.length > 0);
  const sig = boards.map((b) => `${b.file}:${sizeOf(b).w}x${sizeOf(b).h}`).join("|");

  // Change the page/view/tool and lock the entire screen.
  useEffect(() => {
    setFullscreen(null);
  }, [current?.name, view, one, tool]);

  // Self-fitting: the entire artboard looks like a frame, right, not a scroll.
  useLayoutEffect(() => {
    if (!touched.current) fit();
  }, [fit, sig, view, one, current?.name]);

  useEffect(() => {
    const area = areaRef.current;
    if (!area) return;
    const ro = new ResizeObserver(() => {
      if (!touched.current) fit();
    });
    ro.observe(area);
    return () => ro.disconnect();
  }, [fit]);

  // Wheel: Ctrl/Cmd (or pinch) = zoom around the pointer, the rest = pan.
  useEffect(() => {
    const area = areaRef.current;
    if (!area) return;
    const onWheel = (e: WheelEvent) => {
      if (fullscreenRef.current) return;
      e.preventDefault();
      touched.current = true;
      if (e.ctrlKey || e.metaKey) {
        const r = area.getBoundingClientRect();
        wheelZoom(e.deltaY, e.clientX - r.left, e.clientY - r.top);
      } else {
        setVp((v) => ({ ...v, x: v.x - e.deltaX, y: v.y - e.deltaY }));
      }
    };
    area.addEventListener("wheel", onWheel, { passive: false });
    return () => area.removeEventListener("wheel", onWheel);
  }, [wheelZoom]);

  // Artboard does not declare size: iframe self-measures content and reports (see SIZE_PROBE in src-tauri).
  useEffect(() => {
    const onMessage = (e: MessageEvent) => {
      const data = e.data as {
        strixSize?: { w: unknown; h: unknown; live?: unknown };
        strixWheel?: { dy: unknown; x: unknown; y: unknown };
        strixKey?: unknown;
      } | null;
      const frame = Array.from(areaRef.current?.querySelectorAll<HTMLIFrameElement>("iframe.board") ?? []).find(
        (f) => f.contentWindow === e.source,
      );
      if (!frame || !data) return;
      // Full-screen enclosure: only accept Esc to close; zoom/size belongs to the artboard on canvas.
      if (frame.closest(".fs-overlay")) {
        if (data.strixKey === "Escape") setFullscreen(null);
        return;
      }
      // Pinch/Ctrl+roll/Ctrl+-,0 occurs in the iframe: the iframe swallows the event so it moves up here.
      const wheel = data.strixWheel;
      if (wheel && Number.isFinite(wheel.dy) && Number.isFinite(wheel.x) && Number.isFinite(wheel.y)) {
        const fr = frame.getBoundingClientRect();
        const ar = areaRef.current!.getBoundingClientRect();
        const ratio = frame.offsetWidth > 0 ? fr.width / frame.offsetWidth : 1;
        wheelZoom(wheel.dy as number, fr.left - ar.left + (wheel.x as number) * ratio, fr.top - ar.top + (wheel.y as number) * ratio);
        return;
      }
      if (data.strixKey === "Escape") {
        setFullscreen(null);
        return;
      }
      if (typeof data.strixKey === "string") {
        zoomKey(data.strixKey);
        return;
      }
      const size = data.strixSize;
      if (!size || typeof size.h !== "number" || !Number.isFinite(size.h)) return;
      const key = `${frame.dataset.page}/${frame.dataset.file}`;
      const h = Math.min(MAX_AUTO_H, Math.ceil(size.h));
      // Keep the old measurements until the new ones come in, so the artboard doesn't get temporarily shortened when the file changes.
      setAuto((a) => (a[key] === h ? a : { ...a, [key]: h }));
      if (typeof size.live === "boolean") {
        const isLive = size.live;
        setLive((l) => (l[key] === isLive ? l : { ...l, [key]: isLive }));
      }
    };
    window.addEventListener("message", onMessage);
    return () => window.removeEventListener("message", onMessage);
  }, [wheelZoom, zoomKey]);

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
        <div style={{ position: "relative" }}>
          <button className="btn" aria-haspopup="menu" aria-expanded={menu} onClick={() => setMenu(!menu)} style={{ fontWeight: 500 }}>
            {current?.name ?? "No pages"}{Icon.chevronDown(14)}
          </button>
          {menu && (
            <div className="menu" role="menu">
              {pages.map((p) => (
                <button key={p.name} className="btn" role="menuitemradio" aria-checked={p.name === current?.name}
                  onClick={() => {
                    touched.current = false;
                    setPage(p.name);
                    setOne(null);
                    setDraft(null);
                    // The Ask draft now points at the new page, even when the form is hidden.
                    if (p.name !== current?.name) {
                      setAsk((latest) => latest.draft.text ? { ...latest, draft: { ...latest.draft } } : latest);
                    }
                    setMenu(false);
                  }}>
                  <span>{p.name}</span><span className="small muted">{p.boards.length}</span>
                </button>
              ))}
              <p className="small muted" style={{ padding: "6px 12px", margin: 0 }}>New page: ask the Designer to write into .strix/canvas/&lt;page&gt;/.</p>
            </div>
          )}
        </div>
        <div className="seg" role="group" aria-label="View">
          <button aria-pressed={view === "grid"} onClick={() => { touched.current = false; setView("grid"); }}>All</button>
          <button aria-pressed={view === "one"} onClick={() => { touched.current = false; setView("one"); }}>One</button>
        </div>
        {view === "one" && current && (
          <select className="field" style={{ width: "auto", padding: "6px 10px" }} value={one ?? current.boards[0]?.file ?? ""}
            onChange={(e) => { touched.current = false; setOne(e.target.value); }} aria-label="Artboard">
            {current.boards.map((b) => <option key={b.file}>{b.file}</option>)}
          </select>
        )}
        <span className="grow" />
        <button className="btn" aria-pressed={!!fsBoard} disabled={!target}
          title={fsBoard ? "Stop (Esc)" : target ? `Run ${target.file}: try it interactively` : "No artboard to run"}
          onClick={() => setFullscreen(fsBoard ? null : target!.file)}>
          {fsBoard ? <>{Icon.stop(16)} Stop</> : <>{Icon.play(16)} Run</>}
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
      <div className="canvas-area" ref={areaRef}
        style={{ cursor: tool === "pan" ? (drag.current ? "grabbing" : "grab") : undefined }}
        onPointerDown={(e) => { if (tool === "pan") { touched.current = true; drag.current = { x: e.clientX, y: e.clientY, px: vp.x, py: vp.y }; (e.target as HTMLElement).setPointerCapture?.(e.pointerId); } }}
        onPointerMove={(e) => { const d = drag.current; if (d) setVp((v) => ({ ...v, x: d.px + e.clientX - d.x, y: d.py + e.clientY - d.y })); }}
        onPointerUp={() => { drag.current = null; }}>
        {pages.length === 0 ? (
          <div className="empty">
            <p>No designs yet.</p>
            <p className="small">Agents write HTML into <code>.strix/canvas/&lt;page&gt;/&lt;Name&gt;.html</code> in the project folder. Ask the Designer to start.</p>
          </div>
        ) : (
          <div className="boards" ref={boardsRef} style={{ transform: `translate(${vp.x}px, ${vp.y}px) scale(${scale})` }}>
            {groups.map((g) => (
              <div key={g.kind} className="board-group">
                <div className="group-title">{g.kind} <span>{g.items.length}</span></div>
                <div className="board-grid" style={{ gridTemplateColumns: `repeat(${Math.ceil(Math.sqrt(g.items.length))}, max-content)` }}>
            {g.items.map((b) => (
              <div key={b.file} className="board-item">
                {/* Title + synchronized buttons by zoom, as wide as artboard (like Claude Design). */}
                <div className="board-label" style={{ width: sizeOf(b).w, fontSize: Math.max(16, Math.round(sizeOf(b).w / 45)) }}>
                  <b>{b.file.replace(/\.html$/i, "")}</b>
                  <span className="muted">{new Date(b.modified * 1000).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" })}</span>
                  <span className="grow" />
                  {tool === "select" && (live[`${current?.name}/${b.file}`] === true ? (
                    <button className="board-btn" title="Play: open full screen and interact"
                      onPointerDown={(e) => e.stopPropagation()}
                      onClick={() => setFullscreen(b.file)}>
                      ▷ Play
                    </button>
                  ) : live[`${current?.name}/${b.file}`] === false ? (
                    <button className="board-btn" title="View full screen"
                      onPointerDown={(e) => e.stopPropagation()}
                      onClick={() => setFullscreen(b.file)}>
                      {Icon.expand(Math.max(16, Math.round(sizeOf(b).w / 45)))}
                    </button>
                  ) : null)}
                </div>
                <div className="board-wrap"
                  // The artboard marking field will be Run; divided by the ratio so that the strip is not sliced off when shrinking.
                  style={view === "grid" && boards.length > 1 && b.file === target?.file ? { outline: `${2 / scale}px solid var(--accent)` } : undefined}
                  onClick={() => { if (tool === "select") setOne(b.file); }}
                  onDoubleClick={() => { if (tool === "select") setFullscreen(b.file); }}>
                  <iframe className="board" title={b.file} sandbox="allow-scripts"
                    data-file={b.file} data-page={current?.name}
                    style={{ width: sizeOf(b).w, height: sizeOf(b).h, pointerEvents: "none" }}
                    src={canvasUrl(code, current!.name, b.file, version)} />
                  {tool !== "select" && (
                    <div className="shield" style={{ cursor: tool === "pan" ? "inherit" : "crosshair" }}
                      onClick={(e) => {
                        if (tool !== "comment" || !current) return;
                        const r = e.currentTarget.getBoundingClientRect();
                        const x = (e.clientX - r.left) / scale;
                        const y = (e.clientY - r.top) / scale;
                        setDraft((latest) => ({
                          page: current.name,
                          file: b.file,
                          x,
                          y,
                          text: latest?.page === current.name ? latest.text : "",
                        }));
                      }} />
                  )}
                  {draft?.file === b.file && draft.page === current?.name && (
                    <form className="dialog" style={{ position: "absolute", left: draft.x + 12, top: draft.y, width: 280, padding: 12, boxShadow: "0 8px 24px rgba(31,43,40,.2)", zIndex: 2, transform: `scale(${1 / scale})`, transformOrigin: "0 0" }}
                      onSubmit={(e) => { e.preventDefault(); sendComment(); }}
                      onPointerDown={(e) => e.stopPropagation()}>
                      <div className="small muted">{b.file}, at {Math.round(draft.x)},{Math.round(draft.y)}</div>
                      <textarea className="field" rows={3} autoFocus value={draft.text} onChange={(e) => setDraft({ ...draft, text: e.target.value })} placeholder="What should change here?" />
                      <div className="row"><span className="grow" />
                        <button type="button" className="btn" onClick={() => setDraft(null)}>Cancel</button>
                        <button className="pri" disabled={commentSubmission.pending || !draft.text.trim()}>Send to Designer</button>
                      </div>
                    </form>
                  )}
                </div>
              </div>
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
          <span style={{ width: 1, height: 24, background: "var(--line)", margin: "0 4px" }} />
          {ask.open ? (
            <form className="row" onSubmit={(e) => { e.preventDefault(); sendAsk(); }}>
              <input className="field" autoFocus style={{ width: 260, padding: "6px 10px" }} value={ask.draft.text}
                onChange={(e) => setAsk({ open: true, draft: { text: e.target.value } })}
                placeholder={props.isLabels ? `Ask ${askMention}` : "Ask the Designer"}
                onKeyDown={(e) => { if (e.key === "Escape") setAsk((latest) => ({ ...latest, open: false })); }} />
              <button className="pri" disabled={askSubmission.pending || !ask.draft.text.trim()}>Send</button>
            </form>
          ) : (
            <button className="btn" style={{ background: "var(--sunk)" }} onClick={() => setAsk((latest) => ({ ...latest, open: true }))}>Ask Designer</button>
          )}
        </div>
        <div className="zoom" onPointerDown={(e) => e.stopPropagation()}>
          <button className="btn icon-btn" aria-label="Zoom out" title="Zoom out (Ctrl -)" onClick={() => zoomBy(1 / ZOOM_STEP)}>{Icon.minus(16)}</button>
          <button className="btn" style={{ minWidth: 52, padding: "4px 6px" }} aria-label="Fit to view" title="Fit to view (Ctrl+0)" onClick={fit}>{Math.round(vp.s * 100)}%</button>
          <button className="btn icon-btn" aria-label="Zoom in" title="Zoom in (Ctrl +)" onClick={() => zoomBy(ZOOM_STEP)}>{Icon.plus(16)}</button>
        </div>
        {flash && <div className="event" style={{ position: "absolute", left: 16, bottom: 20, background: "var(--surface)", padding: "4px 10px", borderRadius: 8 }}>{flash.message}</div>}
      </div>
    </section>
  );
}

/** Change the ratio to `next` so that the point (cx, cy) in the canvas area is still below the pointer. */
function zoomAt(v: { s: number; x: number; y: number }, next: number, cx: number, cy: number) {
  const s = clampScale(next);
  const k = s / v.s;
  return { s, x: cx - (cx - v.x) * k, y: cy - (cy - v.y) * k };
}

/** Look at a full-frame canvas artboard: the screen is both framed and narrow, the long page fits in width and is vertical. */
function BoardFullscreen(props: { title: string; src: string; size: { w: number; h: number }; onClose: () => void }) {
  const stage = useRef<HTMLDivElement>(null);
  const [k, setK] = useState(1);
  useLayoutEffect(() => {
    const el = stage.current;
    if (!el) return;
    const calc = () => {
      const aw = Math.max(1, el.clientWidth - 48);
      const ah = Math.max(1, el.clientHeight - 48);
      const kw = aw / props.size.w;
      const kh = ah / props.size.h;
      // The long page (co in height reduced to less than 55%) fits in width and rolls vertically in .fs-stage.
      setK(Math.max(0.05, kh >= 0.55 ? Math.min(1, kw, kh) : Math.min(1, kw)));
    };
    calc();
    const ro = new ResizeObserver(calc);
    ro.observe(el);
    return () => ro.disconnect();
  }, [props.size.w, props.size.h]);
  return (
    <div className="fs-overlay" onPointerDown={(e) => e.stopPropagation()}>
      <div className="fs-bar">
        <b>{props.title}</b>
        <span className="grow" />
        <button className="board-btn" onClick={props.onClose} title="Close (Esc)">{Icon.x(16)} Close</button>
      </div>
      <div className="fs-stage" ref={stage}>
        <div className="fs-frame" style={{ width: props.size.w * k, height: props.size.h * k }}>
          <iframe className="board" title={props.title} sandbox="allow-scripts" src={props.src}
            style={{ width: props.size.w, height: props.size.h, transform: `scale(${k})`, transformOrigin: "0 0" }} />
        </div>
      </div>
    </div>
  );
}
