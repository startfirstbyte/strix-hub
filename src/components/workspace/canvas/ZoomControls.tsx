import { Icon } from "../../../lib/icons";
import { ZOOM_STEP } from "./useCanvasViewport";

export default function ZoomControls({ scale, onZoomBy, onFit }: {
  scale: number;
  onZoomBy: (factor: number) => void;
  onFit: () => void;
}) {
  return (
    <div className="zoom" onPointerDown={(e) => e.stopPropagation()}>
      <button className="btn icon-btn" aria-label="Zoom out" title="Zoom out (Ctrl -)" onClick={() => onZoomBy(1 / ZOOM_STEP)}>{Icon.minus(16)}</button>
      <button className="btn canvas-zoom" aria-label="Fit to view" title="Fit to view (Ctrl+0)" onClick={onFit}>{Math.round(scale * 100)}%</button>
      <button className="btn icon-btn" aria-label="Zoom in" title="Zoom in (Ctrl +)" onClick={() => onZoomBy(ZOOM_STEP)}>{Icon.plus(16)}</button>
    </div>
  );
}
