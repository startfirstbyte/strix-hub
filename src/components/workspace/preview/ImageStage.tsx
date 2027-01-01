import { useEffect, useLayoutEffect, useRef, useState, type PointerEvent, type ReactNode } from "react";
import { Icon } from "../../../lib/icons";

const MIN_ZOOM = 0.25;
const MAX_ZOOM = 4;
/** Zoom per pixel of Ctrl/Cmd + wheel travel. A pinch arrives as many small steps, a mouse notch as about 100. */
const WHEEL_RATE = 0.002;

type Size = { width: number; height: number };

/** The scale that shows the whole image, never above 100%. 100% until both sizes are known. */
function fitScale(size: Size | undefined, box: Size | null): number {
  if (!size || !box || size.width <= 0 || size.height <= 0) return 1;
  return Math.min(1, box.width / size.width, box.height / size.height);
}

// One pixel of slack: a fitted image can exceed the stage by a rounding error.
function overflows(size: Size | undefined, box: Size | null, scale: number): boolean {
  if (!size || !box) return false;
  return size.width * scale > box.width + 1 || size.height * scale > box.height + 1;
}

export default function ImageStage({ src, name, path, dimensions, actions, plain = false }: {
  src: string; name: string; path: string; actions?: ReactNode; plain?: boolean;
  dimensions?: Size;
}) {
  const stage = useRef<HTMLDivElement>(null);
  const image = useRef<HTMLImageElement>(null);
  // The point that the next zoom keeps in place: where it is on screen and its share of the image size.
  const anchor = useRef<{ x: number; y: number; fx: number; fy: number } | null>(null);
  const drag = useRef<{ x: number; y: number; left: number; top: number } | null>(null);
  const [panning, setPanning] = useState(false);
  const [size, setSize] = useState(dimensions);
  const [box, setBox] = useState<Size | null>(null);
  const [failed, setFailed] = useState(false);
  const [zoom, setZoom] = useState<number | null>(null);
  useEffect(() => {
    const el = stage.current;
    if (!el || typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver(() => {
      // A hidden stage has no size to fit, and a zoom of 0 would stick.
      if (el.clientWidth && el.clientHeight) setBox({ width: el.clientWidth, height: el.clientHeight });
    });
    observer.observe(el);
    return () => observer.disconnect();
  }, []);
  const fit = fitScale(size, box);
  const scale = zoom ?? fit;
  const pannable = overflows(size, box, scale);

  /** Zooms around `point`, or around the middle of the stage. */
  function zoomTo(next: number, point?: { x: number; y: number }) {
    const rect = image.current?.getBoundingClientRect?.();
    const view = stage.current?.getBoundingClientRect?.();
    if (next !== scale && rect?.width && rect.height && view) {
      const x = point?.x ?? view.left + view.width / 2;
      const y = point?.y ?? view.top + view.height / 2;
      anchor.current = { x, y, fx: (x - rect.left) / rect.width, fy: (y - rect.top) / rect.height };
    }
    setZoom(next);
  }
  useLayoutEffect(() => {
    const point = anchor.current;
    anchor.current = null;
    const el = stage.current;
    const rect = image.current?.getBoundingClientRect?.();
    if (!point || !el || !rect) return;
    el.scrollLeft += rect.left + point.fx * rect.width - point.x;
    el.scrollTop += rect.top + point.fy * rect.height - point.y;
  }, [scale]);

  // Registered by hand because React's wheel listener is passive and cannot stop the app zoom.
  useEffect(() => {
    const el = stage.current;
    if (!el) return;
    function onWheel(event: WheelEvent) {
      if (!(event.ctrlKey || event.metaKey)) return;
      event.preventDefault();
      const travel = event.deltaMode === 0 ? event.deltaY : Math.sign(event.deltaY) * 100;
      const next = scale * Math.exp(-travel * WHEEL_RATE);
      zoomTo(Math.max(Math.min(MIN_ZOOM, fit), Math.min(MAX_ZOOM, next)), { x: event.clientX, y: event.clientY });
    }
    el.addEventListener("wheel", onWheel, { passive: false });
    return () => el.removeEventListener("wheel", onWheel);
  });

  function step(delta: number) {
    zoomTo(Math.max(MIN_ZOOM, Math.min(MAX_ZOOM, scale + delta)));
  }
  function startPan(event: PointerEvent<HTMLDivElement>) {
    const el = event.currentTarget;
    // Touch already pans by scrolling.
    if (!pannable || event.button > 1 || event.pointerType === "touch") return;
    const view = el.getBoundingClientRect?.();
    // A press on a scrollbar belongs to the scrollbar.
    if (view && (event.clientX - view.left >= el.clientWidth || event.clientY - view.top >= el.clientHeight)) return;
    event.preventDefault();
    el.focus({ preventScroll: true });
    el.setPointerCapture?.(event.pointerId);
    drag.current = { x: event.clientX, y: event.clientY, left: el.scrollLeft, top: el.scrollTop };
    setPanning(true);
  }
  function pan(event: PointerEvent<HTMLDivElement>) {
    const from = drag.current;
    if (!from) return;
    event.currentTarget.scrollLeft = from.left + from.x - event.clientX;
    event.currentTarget.scrollTop = from.top + from.y - event.clientY;
  }
  function endPan() {
    drag.current = null;
    setPanning(false);
  }

  const stageClass = ["pv-body pv-stage", plain && "is-plain", pannable && "is-pannable", panning && "is-panning"]
    .filter(Boolean).join(" ");
  return (
    <>
      <div className="pv-tools">
        <span className="pv-path" title={path}>{path}</span>
        <span className="pv-actions">
          <button type="button" className="mini-act" aria-label="Zoom out" disabled={scale <= MIN_ZOOM} onClick={() => step(-0.25)}>{Icon.minus(16)}</button>
          <span className="pv-zoom">{Math.round(scale * 100)}%</span>
          <button type="button" className="mini-act" aria-label="Zoom in" disabled={scale >= MAX_ZOOM} onClick={() => step(0.25)}>{Icon.plus(16)}</button>
          <button type="button" className="mini-act" aria-pressed={zoom === null} onClick={() => setZoom(null)}>Fit</button>
          <button type="button" className="mini-act" aria-pressed={zoom === 1} onClick={() => zoomTo(1)}>100%</button>
          {actions}
        </span>
      </div>
      <div ref={stage} className={stageClass} tabIndex={0}
        onPointerDown={startPan} onPointerMove={pan} onPointerUp={endPan} onPointerCancel={endPan} onLostPointerCapture={endPan}>
        {failed ? <p className="err">Unable to display image.</p> : (
          <img ref={image} src={src} alt={name} draggable={false} style={size ? { width: size.width * scale, height: size.height * scale } : undefined}
            onError={() => setFailed(true)}
            onLoad={dimensions ? undefined : ({ currentTarget }) => setSize({ width: currentTarget.naturalWidth, height: currentTarget.naturalHeight })} />
        )}
      </div>
      {size && <div className="pv-foot">{Math.round(size.width)} × {Math.round(size.height)} px</div>}
    </>
  );
}
