import { memo, type Dispatch, type SetStateAction } from "react";
import { canvasUrl, type CanvasBoard } from "../../../lib/api";
import { Icon } from "../../../lib/icons";
import type { Tool } from "./useCanvasViewport";

export type CommentDraft = { page: string; file: string; x: number; y: number; text: string };

type ArtboardProps = {
  board: CanvasBoard;
  code: string;
  page: string;
  version: number | string;
  width: number;
  height: number;
  scale: number;
  tool: Tool;
  live?: boolean;
  highlighted: boolean;
  /** The comment being written on this artboard. */
  draft: CommentDraft | null;
  setDraft: Dispatch<SetStateAction<CommentDraft | null>>;
  pending: boolean;
  /** Set only with `draft`. */
  onComment?: () => void;
  onSelect: (file: string) => void;
  onFullscreen: (file: string) => void;
};

/**
 * Memoized because panning changes only the layer's transform, many times a second. Every prop must
 * keep its identity across renders of the panel.
 */
export default memo(function Artboard({
  board: b, code, page, version, width, height, scale, tool, live, highlighted,
  draft, setDraft, pending, onComment, onSelect, onFullscreen,
}: ArtboardProps) {
  const fontSize = Math.max(16, Math.round(width / 45));
  return (
    <div className="board-item">
      <div className="board-label" style={{ width, fontSize }}>
        <b>{b.file.replace(/\.html$/i, "")}</b>
        <span className="muted">{new Date(b.modified * 1000).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" })}</span>
        <span className="grow" />
        {tool === "select" && live !== undefined && (
          <button className="board-btn" title={live ? "Play: open full screen and interact" : "View full screen"}
            onPointerDown={(e) => e.stopPropagation()}
            onClick={() => onFullscreen(b.file)}>
            {live ? "▷ Play" : Icon.expand(fontSize)}
          </button>
        )}
      </div>
      <div className="board-wrap"
        // Keep the selected board outline two screen pixels wide at every zoom level.
        style={highlighted ? { outline: `${2 / scale}px solid var(--accent)` } : undefined}
        onClick={() => { if (tool === "select") onSelect(b.file); }}
        onDoubleClick={() => { if (tool === "select") onFullscreen(b.file); }}>
        <iframe className="board" title={b.file} sandbox="allow-scripts"
          data-file={b.file} data-page={page}
          style={{ width, height, pointerEvents: "none" }}
          src={canvasUrl(code, page, b.file, version)} />
        {tool !== "select" && (
          <div className="shield" style={{ cursor: tool === "pan" ? "inherit" : "crosshair" }}
            onClick={(e) => {
              if (tool !== "comment") return;
              const r = e.currentTarget.getBoundingClientRect();
              const x = (e.clientX - r.left) / scale;
              const y = (e.clientY - r.top) / scale;
              setDraft((latest) => ({
                page,
                file: b.file,
                x,
                y,
                text: latest?.page === page ? latest.text : "",
              }));
            }} />
        )}
        {draft?.file === b.file && draft.page === page && (
          <form className="dialog" style={{ position: "absolute", left: draft.x + 12, top: draft.y, width: 280, padding: 12, boxShadow: "0 8px 24px var(--shadow)", zIndex: 2, transform: `scale(${1 / scale})`, transformOrigin: "0 0" }}
            onSubmit={(e) => { e.preventDefault(); onComment?.(); }}
            onPointerDown={(e) => e.stopPropagation()}>
            <div className="small muted">{b.file}, at {Math.round(draft.x)},{Math.round(draft.y)}</div>
            <textarea className="field" rows={3} autoFocus value={draft.text} onChange={(e) => setDraft({ ...draft, text: e.target.value })} placeholder="What should change here?" />
            <div className="row"><span className="grow" />
              <button type="button" className="btn" onClick={() => setDraft(null)}>Cancel</button>
              <button className="pri" disabled={pending || !draft.text.trim()}>Send to Designer</button>
            </div>
          </form>
        )}
      </div>
    </div>
  );
});
