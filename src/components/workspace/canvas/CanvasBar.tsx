import type { ReactNode } from "react";
import type { CanvasBoard } from "../../../lib/api";
import { Icon } from "../../../lib/icons";

/** The bar over the canvas. `children` is the page menu. */
export default function CanvasBar({ listOpen, onToggleList, target, onRun, full, onExpand, onClose, children }: {
  listOpen: boolean;
  onToggleList: () => void;
  /** The artboard Run opens. */
  target: CanvasBoard | undefined;
  onRun: (file: string) => void;
  full: boolean;
  onExpand: () => void;
  onClose: () => void;
  children: ReactNode;
}) {
  const expandLabel = full ? "Show chat" : "Expand canvas";
  return (
    <div className="canvas-bar">
      <button className="btn icon-btn-sm" aria-pressed={listOpen} aria-label="Artboard list"
        title={listOpen ? "Hide artboard list" : "Show artboard list"} onClick={onToggleList}>
        {Icon.sidebar(16)}
      </button>
      {children}
      <span className="grow" />
      <button className="btn" disabled={!target}
        title={target ? `Run ${target.file}: try it interactively` : "No artboard to run"}
        onClick={() => { if (target) onRun(target.file); }}>
        {Icon.play(14)} Run
      </button>
      <button className="btn icon-btn-sm" aria-pressed={full} aria-label={expandLabel}
        title={expandLabel} onClick={onExpand}>{Icon.expand(16)}</button>
      <button className="btn icon-btn-sm" aria-label="Close canvas" title="Close canvas" onClick={onClose}>{Icon.x(16)}</button>
    </div>
  );
}
