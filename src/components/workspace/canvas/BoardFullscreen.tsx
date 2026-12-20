import { useLayoutEffect, useRef, useState } from "react";
import { Icon } from "../../../lib/icons";

/**
 * Run a canvas artboard in a modal dialog that covers the whole app window.
 * A framed screen fits both ways; a long page fits the width and scrolls vertically.
 */
export default function BoardFullscreen(props: { title: string; src: string; size: { w: number; h: number }; onClose: () => void }) {
  const dialog = useRef<HTMLDialogElement>(null);
  const stage = useRef<HTMLDivElement>(null);
  const [k, setK] = useState(1);
  // Open before the measuring effect so the stage has a size; close() returns focus to the opener.
  useLayoutEffect(() => {
    const el = dialog.current;
    if (!el) return;
    el.showModal();
    return () => el.close();
  }, []);
  useLayoutEffect(() => {
    const el = stage.current;
    if (!el) return;
    const calc = () => {
      const aw = Math.max(1, el.clientWidth - 48);
      const ah = Math.max(1, el.clientHeight - 48);
      const kw = aw / props.size.w;
      const kh = ah / props.size.h;
      // Fit tall pages to the width and let the stage scroll vertically.
      setK(Math.max(0.05, kh >= 0.55 ? Math.min(1, kw, kh) : Math.min(1, kw)));
    };
    calc();
    const ro = new ResizeObserver(calc);
    ro.observe(el);
    return () => ro.disconnect();
  }, [props.size.w, props.size.h]);
  return (
    <dialog ref={dialog} className="fs-overlay" aria-label={props.title}
      onCancel={(e) => { e.preventDefault(); props.onClose(); }}
      onPointerDown={(e) => e.stopPropagation()}>
      {/* The dialog covers the frameless window's title bar, so the bar keeps dragging the window. */}
      <div className="fs-bar" data-tauri-drag-region="">
        <b data-tauri-drag-region="">{props.title}</b>
        <span className="grow" data-tauri-drag-region="" />
        <button className="board-btn" onClick={props.onClose} title="Close (Esc)">{Icon.x(16)} Close</button>
      </div>
      <div className="fs-stage" ref={stage}>
        <div className="fs-frame" style={{ width: props.size.w * k, height: props.size.h * k }}>
          <iframe className="board" title={props.title} sandbox="allow-scripts" src={props.src}
            style={{ width: props.size.w, height: props.size.h, transform: `scale(${k})`, transformOrigin: "0 0" }} />
        </div>
      </div>
    </dialog>
  );
}
