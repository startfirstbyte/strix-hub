import { useLayoutEffect, useRef, useState } from "react";
import { Icon } from "../../../lib/icons";
import WindowControls from "../../navigator/WindowControls";
import { kindOf } from "./groupBoards";

/**
 * Run a canvas artboard in a modal dialog that covers the whole app window, edge to edge, with no header:
 * a round Stop button floats at the top left and expands on hover or focus to show the title and window buttons.
 * A desktop page fills the stage at the window's real size and scrolls inside the frame; a tablet or phone
 * design keeps its width, centered, and shrinks only when the window is narrower than the design.
 */
export default function BoardFullscreen(props: { title: string; src: string; size: { w: number; h: number }; onClose: () => void }) {
  const dialog = useRef<HTMLDialogElement>(null);
  const stage = useRef<HTMLDivElement>(null);
  const [area, setArea] = useState({ w: props.size.w, h: props.size.h });
  // Open before the measuring effect so the stage has a size; close() returns focus to the opener.
  useLayoutEffect(() => {
    const el = dialog.current;
    if (!el) return;
    el.showModal();
    // Focus the dialog, not Stop: a focused Stop would open the controls over the design.
    el.focus();
    return () => el.close();
  }, []);
  useLayoutEffect(() => {
    const el = stage.current;
    if (!el) return;
    const measure = () => setArea({ w: Math.max(1, el.clientWidth), h: Math.max(1, el.clientHeight) });
    measure();
    const ro = new ResizeObserver(measure);
    ro.observe(el);
    return () => ro.disconnect();
  }, []);
  const k = Math.min(1, area.w / props.size.w);
  const framed = kindOf(props.size.w) !== "Desktop";
  const page = framed ? { w: props.size.w, h: Math.min(props.size.h, area.h / k) } : { w: area.w / k, h: area.h / k };
  return (
    <dialog ref={dialog} tabIndex={-1} className="fs-overlay" aria-label={props.title}
      onCancel={(e) => { e.preventDefault(); props.onClose(); }}
      onPointerDown={(e) => e.stopPropagation()}>
      {/* The dialog covers the frameless window's title bar, so the floating controls take over dragging and the window buttons. */}
      <div className="fs-controls">
        <button className="fs-stop" onClick={props.onClose} aria-label="Stop" title="Stop (Esc)">{Icon.x(16)}</button>
        <div className="fs-more">
          <b data-tauri-drag-region="" title="Drag to move the window">{props.title}</b>
          {"__TAURI_INTERNALS__" in window && <WindowControls preview={false} />}
        </div>
      </div>
      <div className="fs-stage" ref={stage}>
        <div className="fs-frame" style={{ width: page.w * k, height: page.h * k }}>
          <iframe className="board" title={props.title} sandbox="allow-scripts" src={props.src}
            style={{ width: page.w, height: page.h, transform: `scale(${k})`, transformOrigin: "0 0" }} />
        </div>
      </div>
    </dialog>
  );
}
