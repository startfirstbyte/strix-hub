import { useEffect, useRef, useState, type ReactNode } from "react";
import { Icon } from "../../../lib/icons";

export default function ImageStage({ src, name, path, dimensions, actions, plain = false }: {
  src: string; name: string; path: string; actions?: ReactNode; plain?: boolean;
  dimensions?: { width: number; height: number };
}) {
  const stage = useRef<HTMLDivElement>(null);
  const [size, setSize] = useState(dimensions);
  const [failed, setFailed] = useState(false);
  const [zoom, setZoom] = useState<number | null>(null);
  const [fit, setFit] = useState(1);
  useEffect(() => {
    const el = stage.current;
    if (!el || !size || typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver(() => {
      // A hidden stage or an empty image has no size to fit, and a zoom of 0 would stick.
      if (!el.clientWidth || !el.clientHeight || size.width <= 0 || size.height <= 0) return;
      setFit(Math.min(1, el.clientWidth / size.width, el.clientHeight / size.height));
    });
    observer.observe(el);
    return () => observer.disconnect();
  }, [size]);
  const scale = zoom ?? fit;
  function step(delta: number) {
    setZoom(Math.max(0.25, Math.min(4, scale + delta)));
  }
  return (
    <>
      <div className="pv-tools">
        <span className="pv-path" title={path}>{path}</span>
        <span className="pv-actions">
          <button type="button" className="mini-act" aria-label="Zoom out" disabled={scale <= 0.25} onClick={() => step(-0.25)}>{Icon.minus(16)}</button>
          <span className="pv-zoom">{Math.round(scale * 100)}%</span>
          <button type="button" className="mini-act" aria-label="Zoom in" disabled={scale >= 4} onClick={() => step(0.25)}>{Icon.plus(16)}</button>
          <button type="button" className="mini-act" aria-pressed={zoom === null} onClick={() => setZoom(null)}>Fit</button>
          <button type="button" className="mini-act" aria-pressed={zoom === 1} onClick={() => setZoom(1)}>100%</button>
          {actions}
        </span>
      </div>
      <div ref={stage} className={plain ? "pv-body pv-stage is-plain" : "pv-body pv-stage"} tabIndex={0}>
        {failed ? <p className="err">Unable to display image.</p> : (
          <img src={src} alt={name} style={size ? { width: size.width * scale, height: size.height * scale } : undefined}
            onError={() => setFailed(true)}
            onLoad={dimensions ? undefined : ({ currentTarget }) => setSize({ width: currentTarget.naturalWidth, height: currentTarget.naturalHeight })} />
        )}
      </div>
      {size && <div className="pv-foot">{Math.round(size.width)} × {Math.round(size.height)} px</div>}
    </>
  );
}
