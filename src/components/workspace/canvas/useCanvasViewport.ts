import { useCallback, useEffect, useLayoutEffect, useRef, useState } from "react";
import type { CanvasBoard } from "../../../lib/api";
import type { ReceivedProbeMessage } from "../../../lib/canvasProbeMessage";
import { groupBoards } from "./groupBoards";

export type Tool = "select" | "pan" | "comment";

/** The size of the artboard when the agent doesn't declare `<meta name="strix:size">`: guess the file name. */
const MOBILE_NAME = /(^|[^a-z])(mobile|phone|iphone|android|ios)([^a-z]|$)/i;
const DESKTOP = { w: 1440, h: 900 };
const MOBILE = { w: 390, h: 844 };
// Separate camelCase/PascalCase ("LoginMobile" -> "Mobile Login") before searching for the keyword.
const defaultSize = (file: string) => (MOBILE_NAME.test(file.replace(/([a-z])([A-Z])/g, "$1 $2")) ? MOBILE : DESKTOP);

const MIN_SCALE = 0.05;
const MAX_SCALE = 4;
/** Every time you press a button or a +/- key, you change the ratio. */
export const ZOOM_STEP = 1.25;
/** Leave room for the floating toolbar at the bottom when fit. */
const FIT_BOTTOM = 64;
/** The canvas area is so narrow that the zoom cluster is on the toolbar (see styles/canvas.css), leaving both. */
const ZOOM_STACK_WIDTH = 680;
const FIT_BOTTOM_STACKED = 128;
/** Screen pixels kept around a single artboard when centering it. */
const FOCUS_PADDING = 24;

/** Limit self-measured heights, avoid content using vh units as a perpetual iframe. */
const MAX_AUTO_H = 4000;

const clampScale = (s: number) => Math.max(MIN_SCALE, Math.min(MAX_SCALE, s));

/** The part of the canvas area not covered by the floating toolbar and zoom cluster. */
function visibleSize(area: HTMLElement) {
  const w = area.clientWidth;
  return { w, h: area.clientHeight - (w <= ZOOM_STACK_WIDTH ? FIT_BOTTOM_STACKED : FIT_BOTTOM) };
}

/** Change the ratio to `next` so that the point (cx, cy) in the canvas area is still below the pointer. */
function zoomAt(v: { s: number; x: number; y: number }, next: number, cx: number, cy: number) {
  const s = clampScale(next);
  const k = s / v.s;
  return { s, x: cx - (cx - v.x) * k, y: cy - (cy - v.y) * k };
}

/**
 * A wheel event inside an artboard, moved to canvas area coordinates. Null when the artboard sent none
 * or a value is not a number.
 */
function wheelInArea(wheel: ReceivedProbeMessage["strixWheel"], frame: HTMLIFrameElement, area: HTMLElement) {
  if (!wheel || !Number.isFinite(wheel.dy) || !Number.isFinite(wheel.x) || !Number.isFinite(wheel.y)) return null;
  const fr = frame.getBoundingClientRect();
  const ar = area.getBoundingClientRect();
  const ratio = frame.offsetWidth > 0 ? fr.width / frame.offsetWidth : 1;
  return {
    deltaY: wheel.dy as number,
    cx: fr.left - ar.left + (wheel.x as number) * ratio,
    cy: fr.top - ar.top + (wheel.y as number) * ratio,
  };
}

export function useCanvasViewport(boards: CanvasBoard[], page: string | undefined, tool: Tool) {
  // Looking angle: s = ratio (1 = 100%), (x, y) = movement of the artboard layer in the canvas area.
  const [vp, setVp] = useState({ s: 1, x: 0, y: 0 });
  const areaRef = useRef<HTMLDivElement>(null);
  const boardsRef = useRef<HTMLDivElement>(null);
  // true when users self-zoom/pan: stop auto-fit and auto-centering until they click the fit button or change the page/artboard.
  const touchedRef = useRef(false);
  // The artboard being kept centered, as the layout settles, until the user zooms or pans.
  const focusedRef = useRef<string | null>(null);
  // The artboard is in Play mode. The default artboard is for viewing only: the iframe
  // does not accept mouse/keyboard so it must always be pushed, scratched, pulled and controlled canvas.
  // The static (no script) page has a full-screen view button; the script/handler page has a Play button.
  const [live, setLive] = useState<Record<string, boolean>>({});
  const [fullscreen, setFullscreen] = useState<string | null>(null);
  const fullscreenRef = useRef(false);
  useLayoutEffect(() => {
    fullscreenRef.current = fullscreen !== null;
  }, [fullscreen]);

  // Content height is self-declared by the iframe (when the agent does not declare strix:size), followed by "page/file".
  const [auto, setAuto] = useState<Record<string, number>>({});

  /** Extend so that the entire artboard appears to be narrowing the canvas area (not oversizing 100%). */
  const fitAll = useCallback(() => {
    const area = areaRef.current;
    const layer = boardsRef.current;
    if (!area || !layer) return;
    const { w: aw, h: ah } = visibleSize(area);
    const bw = layer.offsetWidth;
    const bh = layer.offsetHeight;
    if (aw <= 0 || ah <= 0 || !bw || !bh) return;
    const s = Math.max(MIN_SCALE, Math.min(1, aw / bw, ah / bh));
    touchedRef.current = false;
    setVp({ s, x: (aw - bw * s) / 2, y: Math.max(0, (ah - bh * s) / 2) });
  }, []);

  /** Center one artboard, fully visible at no more than 100%. False when it is not mounted or has no size yet. */
  const center = useCallback((file: string): boolean => {
    const area = areaRef.current;
    const frame = Array.from(boardsRef.current?.querySelectorAll<HTMLIFrameElement>("iframe.board") ?? [])
      .find((f) => f.dataset.file === file);
    // Nothing between `.board-item` and `.boards` is positioned, so these offsets are in the unscaled layer.
    const item = frame?.closest<HTMLElement>(".board-item");
    if (!area || !item) return false;
    const { w: aw, h: ah } = visibleSize(area);
    const { offsetLeft: left, offsetTop: top, offsetWidth: w, offsetHeight: h } = item;
    if (aw <= 0 || ah <= 0 || !w || !h) return false;
    const s = clampScale(Math.min(1, (aw - 2 * FOCUS_PADDING) / w, (ah - 2 * FOCUS_PADDING) / h));
    setVp({ s, x: (aw - w * s) / 2 - left * s, y: (ah - h * s) / 2 - top * s });
    return true;
  }, []);

  /**
   * Center one artboard and keep it centered as the layout settles (its frame mounts after a page change, and
   * artboards without a declared size report their height late), until the user zooms or pans.
   */
  const focusBoard = useCallback((file: string) => {
    focusedRef.current = file;
    touchedRef.current = false;
    center(file);
  }, [center]);

  /** Auto-fit after a layout change: keep the focused artboard centered, otherwise fit everything. */
  const refit = useCallback(() => {
    const file = focusedRef.current;
    if (file && center(file)) return;
    fitAll();
  }, [center, fitAll]);

  /** The fit button and shortcuts: fit everything. */
  const fit = useCallback(() => {
    focusedRef.current = null;
    fitAll();
  }, [fitAll]);

  /** Hand the view back to auto-fit, for a new page or artboard. */
  const resetView = useCallback(() => {
    focusedRef.current = null;
    touchedRef.current = false;
  }, []);

  /** Zoom by button/key: around the center of the canvas. */
  const zoomBy = useCallback((factor: number) => {
    const area = areaRef.current;
    if (!area) return;
    touchedRef.current = true;
    setVp((v) => zoomAt(v, v.s * factor, area.clientWidth / 2, area.clientHeight / 2));
  }, []);

  /** Zoom by wheel/pinch: around the point (cx, cy) calculated by canvas area. */
  const wheelZoom = useCallback((deltaY: number, cx: number, cy: number) => {
    touchedRef.current = true;
    // The mouse scroll + Ctrl sends each node ±100; the two-fingered touchpad sends many
    // small events (several units), so a larger coefficient is needed to see the finger zoom.
    // Continuous deltaY (no jump threshold): ~1% per unit, maximum ~16% per event.
    const step = Math.max(-0.15, Math.min(0.15, -deltaY * 0.01));
    setVp((v) => zoomAt(v, v.s * Math.exp(step), cx, cy));
  }, []);

  /** Ctrl/Cmd + `+`, `-`, `0`: release, record, fit. Returns true if the key has been processed. */
  const zoomKey = useCallback((key: string) => {
    if (key === "=" || key === "+") zoomBy(ZOOM_STEP);
    else if (key === "-" || key === "_") zoomBy(1 / ZOOM_STEP);
    else if (key === "0") fit();
    else return false;
    return true;
  }, [zoomBy, fit]);

  // Shift+1: reset; Ctrl/Cmd + `+`/`-`/`0`: zoom instead of zooming the entire page of the webview.
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        setFullscreen(null);
        return;
      }
      if (fullscreenRef.current || areaRef.current?.closest("[hidden]")) return;
      const t = e.target as HTMLElement | null;
      if (t && (t.isContentEditable || /^(INPUT|TEXTAREA|SELECT)$/.test(t.tagName))) return;
      if ((e.ctrlKey || e.metaKey) && !e.altKey && zoomKey(e.key)) {
        e.preventDefault();
        return;
      }
      if (e.shiftKey && (e.key === "!" || e.code === "Digit1")) fit();
    };
    // Capture, so the canvas claims these keys before the app zoom listener, whichever mounted first.
    window.addEventListener("keydown", onKey, true);
    return () => window.removeEventListener("keydown", onKey, true);
  }, [fit, zoomKey]);

  // Signature artboards (name + size, not including timing) only fit back when the layout changes, not every poll.
  // The size of the report is used as a whole; otherwise, the size is assumed by name, only higher if the content is longer.
  const sizeOf = (b: { file: string; width: number | null; height: number | null }) => {
    if (b.width && b.height) return { w: b.width, h: b.height };
    const base = defaultSize(b.file);
    return { w: base.w, h: Math.max(base.h, auto[`${page}/${b.file}`] ?? 0) };
  };
  const groups = groupBoards(boards, (b) => sizeOf(b).w);
  const sig = boards.map((b) => `${b.file}:${sizeOf(b).w}x${sizeOf(b).h}:${b.group ?? ""}`).join("|");

  // Change the page/tool and lock the entire screen.
  useEffect(() => {
    // eslint-disable-next-line react-hooks/set-state-in-effect -- leaves full screen when the view under it changes.
    setFullscreen(null);
  }, [page, tool]);

  // Self-fitting: the entire artboard looks like a frame, right, not a scroll.
  useLayoutEffect(() => {
    if (!touchedRef.current) refit();
  }, [refit, sig, page]);

  useEffect(() => {
    const area = areaRef.current;
    if (!area) return;
    const ro = new ResizeObserver(() => {
      if (!touchedRef.current) refit();
    });
    ro.observe(area);
    return () => ro.disconnect();
  }, [refit]);

  // Wheel: Ctrl/Cmd (or pinch) = zoom around the pointer, the rest = pan.
  useEffect(() => {
    const area = areaRef.current;
    if (!area) return;
    const onWheel = (e: WheelEvent) => {
      if (fullscreenRef.current) return;
      e.preventDefault();
      touchedRef.current = true;
      if (e.ctrlKey || e.metaKey) {
        const r = area.getBoundingClientRect();
        wheelZoom(e.deltaY, e.clientX - r.left, e.clientY - r.top);
      } else {
        setVp((v) => ({ ...v, x: v.x - e.deltaX, y: v.y - e.deltaY }));
      }
    };
    area.addEventListener("wheel", onWheel, { passive: false });
    return () => area.removeEventListener("wheel", onWheel);
  }, [wheelZoom]);

  // Artboard does not declare size: iframe self-measures content and reports (see src/canvas-probe/probe.js).
  useEffect(() => {
    const recordSize = (frame: HTMLIFrameElement, size: ReceivedProbeMessage["strixSize"]) => {
      if (!size || typeof size.h !== "number" || !Number.isFinite(size.h)) return;
      const key = `${frame.dataset.page}/${frame.dataset.file}`;
      const h = Math.min(MAX_AUTO_H, Math.ceil(size.h));
      // Keep the old measurements until the new ones come in, so the artboard doesn't get temporarily shortened when the file changes.
      setAuto((a) => (a[key] === h ? a : { ...a, [key]: h }));
      if (typeof size.live === "boolean") {
        const isLive = size.live;
        setLive((l) => (l[key] === isLive ? l : { ...l, [key]: isLive }));
      }
    };
    const onMessage = (e: MessageEvent) => {
      // Only the field names are asserted: every value is checked before use.
      const data = e.data as ReceivedProbeMessage | null;
      const area = areaRef.current;
      if (!area) return;
      const frame = Array.from(area.querySelectorAll<HTMLIFrameElement>("iframe.board")).find(
        (f) => f.contentWindow === e.source,
      );
      if (!frame || !data) return;
      // Full-screen enclosure: only accept Esc to close; zoom/size belongs to the artboard on canvas.
      if (frame.closest(".fs-overlay")) {
        if (data.strixKey === "Escape") setFullscreen(null);
        return;
      }
      // Pinch/Ctrl+roll/Ctrl+-,0 occurs in the iframe: the iframe swallows the event so it moves up here.
      const wheel = wheelInArea(data.strixWheel, frame, area);
      if (wheel) {
        wheelZoom(wheel.deltaY, wheel.cx, wheel.cy);
        return;
      }
      if (data.strixKey === "Escape") {
        setFullscreen(null);
        return;
      }
      if (typeof data.strixKey === "string") {
        zoomKey(data.strixKey);
        return;
      }
      recordSize(frame, data.strixSize);
    };
    window.addEventListener("message", onMessage);
    return () => window.removeEventListener("message", onMessage);
  }, [wheelZoom, zoomKey]);

  return { vp, setVp, areaRef, boardsRef, touchedRef, resetView, live, fullscreen, setFullscreen, fit, focusBoard, zoomBy, groups, sizeOf };
}
