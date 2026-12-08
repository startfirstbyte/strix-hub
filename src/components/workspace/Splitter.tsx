import { useEffect, useRef, useState } from "react";

const WIDTH_KEY = "strix.chatWidth";
const DEFAULT_WIDTH = 420;
// Khớp với min-width của .room.split và .canvas trong styles.css.
const MIN_CHAT = 320;
const MIN_CANVAS = 360;
/** Mỗi lần bấm phím mũi tên đổi bấy nhiêu px. */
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
  } catch { /* localStorage bị chặn: bỏ qua */ }
}

/** Độ rộng khung chat khi mở canvas, nhớ qua các lần mở app. */
export function useChatWidth() {
  return useState(loadWidth);
}

/** Độ rộng đang hiện của chat (cửa sổ hẹp thì flex đã co lại) và mức rộng nhất còn chừa đủ chỗ cho canvas. */
function measure(bar: HTMLElement) {
  const chat = bar.previousElementSibling as HTMLElement;
  const max = bar.parentElement!.clientWidth - bar.offsetWidth - MIN_CANVAS;
  return { width: chat.offsetWidth, max: Math.max(MIN_CHAT, max) };
}

const clamp = (w: number, max: number) => Math.round(Math.max(MIN_CHAT, Math.min(max, w)));

/** Thanh kéo dọc giữa chat và canvas. Phải nằm ngay sau khung chat. */
export default function Splitter({ width, onResize }: { width: number; onResize: (width: number) => void }) {
  const drag = useRef<{ x: number; width: number; max: number; last: number | null } | null>(null);

  // Thanh kéo biến mất giữa lúc đang kéo (đóng hoặc phóng to canvas) thì vẫn trả lại con trỏ.
  useEffect(() => () => document.body.classList.remove("resizing"), []);

  return (
    <div className="splitter" role="separator" tabIndex={0} aria-orientation="vertical" aria-label="Resize chat"
      aria-valuemin={MIN_CHAT} aria-valuenow={width} title="Drag to resize, double-click to reset"
      onPointerDown={(e) => {
        if (e.button !== 0) return;
        e.preventDefault();
        e.currentTarget.setPointerCapture(e.pointerId);
        drag.current = { x: e.clientX, ...measure(e.currentTarget), last: null };
        // Chặn iframe canvas nuốt sự kiện chuột trong lúc kéo.
        document.body.classList.add("resizing");
      }}
      onPointerMove={(e) => {
        const d = drag.current;
        if (!d || (d.last === null && e.clientX === d.x)) return;
        d.last = clamp(d.width + e.clientX - d.x, d.max);
        onResize(d.last);
      }}
      // Chạy sau cả pointerup lẫn pointercancel.
      onLostPointerCapture={() => {
        const d = drag.current;
        drag.current = null;
        document.body.classList.remove("resizing");
        if (d && d.last !== null) saveWidth(d.last);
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
        saveWidth(next);
        onResize(next);
      }} />
  );
}
