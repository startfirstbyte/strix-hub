import { useEffect, useLayoutEffect, useRef, useState } from "react";

const WIDTH_KEY = "strix.chatWidth";
const DEFAULT_WIDTH = 420;
// Compatible with the min-width of .room.split and .canvas in styles/chat.css and styles/canvas.css.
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

function saveWidth(width: number | null, key: string) {
  try {
    if (width === null) localStorage.removeItem(key);
    else localStorage.setItem(key, String(width));
  } catch { /* LocalStorage blocked: ignored */ }
}

/** Chat frame width when you open the canvas, remember to open the app. */
export function useChatWidth() {
  return useState(loadWidth);
}

/** The pane that a bar resizes. Room info keeps its width, so the bar at the edge of Canvas resizes the chat too. */
function paneOf(bar: HTMLElement) {
  let pane = bar.previousElementSibling as HTMLElement;
  while (pane.matches(".side-panel, .splitter")) pane = pane.previousElementSibling as HTMLElement;
  return pane;
}

/** The existing width of the chat (the narrow window is narrowed by the flex) and the widest one leaves enough room for the canvas. */
function measure(bar: HTMLElement, min: number, remaining: number, limit: number) {
  const chat = paneOf(bar);
  // Room info can sit between the chat and Canvas. A pane that does not shrink keeps its width, others keep their minimum.
  let reserved = 0;
  for (let next = chat.nextElementSibling as HTMLElement | null; next; next = next.nextElementSibling as HTMLElement | null) {
    if (next === bar || next.hidden) continue;
    const { flexShrink, minWidth } = getComputedStyle(next);
    reserved += flexShrink === "0" ? next.offsetWidth : parseFloat(minWidth) || 0;
  }
  reserved ||= remaining;
  const max = bar.parentElement!.clientWidth - bar.offsetWidth - reserved;
  return { width: chat.offsetWidth, max: Math.max(min, Math.min(limit, max)) };
}

const clamp = (w: number, max: number, min: number) => Math.round(Math.max(min, Math.min(max, w)));

/** It's a vertical drawer between the chat and the canvas. */
export default function Splitter({ onResize, sidebar = false, label = sidebar ? "Resize sidebar" : "Resize chat" }: {
  onResize: (width: number) => void;
  sidebar?: boolean;
  label?: string;
}) {
  const min = sidebar ? 180 : MIN_CHAT;
  const remaining = sidebar ? 320 : MIN_CANVAS;
  const limit = sidebar ? 420 : Infinity;
  const initial = sidebar ? 272 : DEFAULT_WIDTH;
  const key = sidebar ? "strix.sidebarWidth" : WIDTH_KEY;
  const bar = useRef<HTMLDivElement>(null);
  const drag = useRef<{ x: number; width: number; max: number; last: number | null } | null>(null);
  // Screen reader: the measurement is present, not the saved number (the narrow window shrinks the chat).
  const [shown, setShown] = useState({ width: initial, max: initial });

  useLayoutEffect(() => {
    const el = bar.current!;
    const update = () => setShown(measure(el, min, remaining, limit));
    const ro = new ResizeObserver(update);
    const pane = paneOf(el);
    ro.observe(pane);
    ro.observe(el.parentElement!);
    // Room info opens next to Canvas without changing the chat width.
    if (!sidebar) for (let next = pane.nextElementSibling; next; next = next.nextElementSibling) ro.observe(next);
    // Opening Canvas changes the minimum workspace width even when the sidebar stays the same size.
    const observer = sidebar && el.nextElementSibling ? new MutationObserver(update) : null;
    if (observer) observer.observe(el.nextElementSibling!, { childList: true });
    return () => { ro.disconnect(); observer?.disconnect(); };
  }, [min, remaining, limit, sidebar]);

  // The drawer disappears in the middle of the drawing (pulling or magnifying the canvas) but returns the pointer.
  useEffect(() => () => document.body.classList.remove("resizing"), []);

  return (
    <div ref={bar} className="splitter" role="separator" tabIndex={0} aria-orientation="vertical" aria-label={label}
      aria-valuemin={min} aria-valuemax={shown.max} aria-valuenow={shown.width} title="Drag to resize, double-click to reset"
      onPointerDown={(e) => {
        if (e.button !== 0) return;
        e.preventDefault();
        e.currentTarget.setPointerCapture(e.pointerId);
        drag.current = { x: e.clientX, ...measure(e.currentTarget, min, remaining, limit), last: null };
        // Block the iframe canvas swallowing the mouse event while pulling.
        document.body.classList.add("resizing");
      }}
      onPointerMove={(e) => {
        const d = drag.current;
        if (!d) return;
        const next = clamp(d.width + e.clientX - d.x, d.max, min);
        // Nothing changes on the screen (including pulling into the limit) keeps the number remembered.
        if (d.last === null && next === d.width) return;
        d.last = next;
        // The drawer just changes the frame, not repaints the room every time the mouse moves.
        paneOf(e.currentTarget).style.flexBasis = `${next}px`;
      }}
      // Run after both the pointerup and the pointercancel.
      onLostPointerCapture={() => {
        const d = drag.current;
        drag.current = null;
        document.body.classList.remove("resizing");
        if (d && d.last !== null) {
          saveWidth(d.last, key);
          onResize(d.last);
        }
      }}
      onDoubleClick={() => {
        saveWidth(null, key);
        onResize(initial);
      }}
      onKeyDown={(e) => {
        if (e.key !== "ArrowLeft" && e.key !== "ArrowRight") return;
        e.preventDefault();
        const now = measure(e.currentTarget, min, remaining, limit);
        const next = clamp(now.width + (e.key === "ArrowLeft" ? -KEY_STEP : KEY_STEP), now.max, min);
        if (next === now.width) return;
        saveWidth(next, key);
        onResize(next);
      }} />
  );
}
