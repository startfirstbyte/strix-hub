import { useLayoutEffect, useRef, useState } from "react";
import { Icon } from "../../../lib/icons";

/** Look at a full-frame canvas artboard: the screen is both framed and narrow, the long page fits in width and is vertical. */
export default function BoardFullscreen(props: { title: string; src: string; size: { w: number; h: number }; onClose: () => void }) {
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
      // Fit tall pages to the width and let the stage scroll vertically.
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
