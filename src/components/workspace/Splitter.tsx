import { useEffect, useLayoutEffect, useRef, useState } from "react";

const WIDTH_KEY = "strix.chatWidth";
const DEFAULT_WIDTH = 420;
// Compatible with the min-width of .room.split and .canvas in styles.css.
const MIN_CHAT = 320;
const MIN_CANVAS = 360;
/** Every time you press an arrow key, that's how many pixels you change. */
const KEY_STEP = 16;

function loadWidth(): number {
  try {
    const n = Number(localStorage.getItem(WIDTH_KEY));
    return Number.isFinite(n) && n >= MIN_CHAT ? n : DEFAULT_WIDTH;
  } catch {
    return DEFAULT_WIDTH;
  }
}

function saveWidth(width: number | null) {
  try {
    if (width === null) localStorage.removeItem(WIDTH_KEY);
    else localStorage.setItem(WIDTH_KEY, String(width));
  } catch { /* LocalStorage blocked: ignored */ }
}

/** Chat frame width when you open the canvas, remember to open the app. */
export function useChatWidth() {
  return useState(loadWidth);
}

/** The existing width of the chat (the narrow window is narrowed by the flex) and the widest one leaves enough room for the canvas. */
function measure(bar: HTMLElement) {
  const chat = bar.previousElementSibling as HTMLElement;
  const max = bar.parentElement!.clientWidth - bar.offsetWidth - MIN_CANVAS;
  return { width: chat.offsetWidth, max: Math.max(MIN_CHAT, max) };
}

const clamp = (w: number, max: number) => Math.round(Math.max(MIN_CHAT, Math.min(max, w)));

/** It's a vertical drawer between the chat and the canvas. */
export default function Splitter({ onResize }: { onResize: (width: number) => void }) {
  const bar = useRef<HTMLDivElement>(null);
  const drag = useRef<{ x: number; width: number; max: number; last: number | null } | null>(null);
  // Screen reader: the measurement is present, not the saved number (the narrow window shrinks the chat).
  const [shown, setShown] = useState({ width: DEFAULT_WIDTH, max: DEFAULT_WIDTH });

  useLayoutEffect(() => {
    const el = bar.current!;
    const ro = new ResizeObserver(() => setShown(measure(el)));
    ro.observe(el.previousElementSibling!);
    ro.observe(el.parentElement!);
    return () => ro.disconnect();
  }, []);

  // The drawer disappears in the middle of the drawing (pulling or magnifying the canvas) but returns the pointer.
  useEffect(() => () => document.body.classList.remove("resizing"), []);

  return (
    <div ref={bar} className="splitter" role="separator" tabIndex={0} aria-orientation="vertical" aria-label="Resize chat"
      aria-valuemin={MIN_CHAT} aria-valuemax={shown.max} aria-valuenow={shown.width} title="Drag to resize, double-click to reset"
      onPointerDown={(e) => {
        if (e.button !== 0) return;
        e.preventDefault();
        e.currentTarget.setPointerCapture(e.pointerId);
        drag.current = { x: e.clientX, ...measure(e.currentTarget), last: null };
        // Block the iframe canvas swallowing the mouse event while pulling.
        document.body.classList.add("resizing");
      }}
      onPointerMove={(e) => {
        const d = drag.current;
        if (!d) return;
        const next = clamp(d.width + e.clientX - d.x, d.max);
        // Nothing changes on the screen (including pulling into the limit) keeps the number remembered.
        if (d.last === null && next === d.width) return;
        d.last = next;
        // The drawer just changes the frame, not repaints the room every time the mouse moves.
        (e.currentTarget.previousElementSibling as HTMLElement).style.flexBasis = `${next}px`;
      }}
      // Run after both the pointerup and the pointercancel.
      onLostPointerCapture={() => {
        const d = drag.current;
        drag.current = null;
        document.body.classList.remove("resizing");
        if (d && d.last !== null) {
          saveWidth(d.last);
          onResize(d.last);
        }
      }}
      onDoubleClick={() => {
        saveWidth(null);
        onResize(DEFAULT_WIDTH);
      }}
      onKeyDown={(e) => {
        if (e.key !== "ArrowLeft" && e.key !== "ArrowRight") return;
        e.preventDefault();
        const now = measure(e.currentTarget);
        const next = clamp(now.width + (e.key === "ArrowLeft" ? -KEY_STEP : KEY_STEP), now.max);
        if (next === now.width) return;
        saveWidth(next);
        onResize(next);
      }} />
  );
}
