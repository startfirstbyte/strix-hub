import { useRef, useState, type Dispatch, type PointerEvent, type RefObject, type SetStateAction } from "react";
import type { Tool } from "./useCanvasViewport";

type View = { s: number; x: number; y: number };

/** Dragging the canvas with the Pan tool: the pointer handlers of the canvas area and its cursor. */
export function usePanDrag(tool: Tool, { vp, setVp, touchedRef }: {
  vp: View;
  setVp: Dispatch<SetStateAction<View>>;
  touchedRef: RefObject<boolean>;
}) {
  const dragRef = useRef<{ x: number; y: number; px: number; py: number } | null>(null);
  // Mirrors `dragRef` for the cursor, which must change even when the pointer does not move.
  const [dragging, setDragging] = useState(false);
  const panCursor = dragging ? "grabbing" : "grab";

  function onPointerDown(e: PointerEvent<HTMLDivElement>) {
    if (tool !== "pan") return;
    touchedRef.current = true;
    dragRef.current = { x: e.clientX, y: e.clientY, px: vp.x, py: vp.y };
    setDragging(true);
    (e.target as HTMLElement).setPointerCapture?.(e.pointerId);
  }

  function onPointerMove(e: PointerEvent<HTMLDivElement>) {
    const d = dragRef.current;
    if (d) setVp((v) => ({ ...v, x: d.px + e.clientX - d.x, y: d.py + e.clientY - d.y }));
  }

  function endDrag() {
    dragRef.current = null;
    setDragging(false);
  }

  return {
    cursor: tool === "pan" ? panCursor : undefined,
    handlers: { onPointerDown, onPointerMove, onPointerUp: endDrag, onPointerCancel: endDrag },
  };
}
