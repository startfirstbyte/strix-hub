import { getCurrentWebview } from "@tauri-apps/api/webview";

/** Scale factors of the whole interface, applied by the desktop webview. */
export const ZOOM_LEVELS = [0.8, 0.9, 1, 1.1, 1.25, 1.5] as const;

export type ZoomLevel = typeof ZOOM_LEVELS[number];
export type ZoomAction = "in" | "out" | "reset";

const DEFAULT_ZOOM: ZoomLevel = 1;
const KEY = "strix.zoom";
/** Wheel distance for one level. A mouse notch exceeds it at once; the small deltas of a pinch add up to it. */
const WHEEL_STEP = 20;

export function savedZoom(): ZoomLevel {
  try {
    const value = Number(localStorage.getItem(KEY));
    return ZOOM_LEVELS.find(level => level === value) ?? DEFAULT_ZOOM;
  } catch {
    return DEFAULT_ZOOM;
  }
}

export function stepZoom(level: ZoomLevel, action: ZoomAction): ZoomLevel {
  if (action === "reset") return DEFAULT_ZOOM;
  const next = ZOOM_LEVELS.indexOf(level) + (action === "in" ? 1 : -1);
  return ZOOM_LEVELS[Math.max(0, Math.min(ZOOM_LEVELS.length - 1, next))];
}

export function zoomActionForKey(
  event: Pick<KeyboardEvent, "key" | "ctrlKey" | "metaKey" | "altKey">,
): ZoomAction | null {
  if (!(event.ctrlKey || event.metaKey) || event.altKey) return null;
  if (event.key === "=" || event.key === "+") return "in";
  if (event.key === "-" || event.key === "_") return "out";
  return event.key === "0" ? "reset" : null;
}

let level: ZoomLevel | null = null;
let reportError: (reason: unknown) => void = console.warn;
const listeners = new Set<() => void>();

export function currentZoom(): ZoomLevel {
  level ??= savedZoom();
  return level;
}

export function subscribeZoom(listener: () => void) {
  listeners.add(listener);
  return () => { listeners.delete(listener); };
}

/** A plain browser has no webview API and keeps its own zoom. */
function isDesktopApp() {
  return "__TAURI_INTERNALS__" in window;
}

async function applyZoom(next: ZoomLevel) {
  if (!isDesktopApp()) return;
  try {
    await getCurrentWebview().setZoom(next);
  } catch (error) {
    reportError(error);
  }
}

export function changeZoom(action: ZoomAction) {
  const next = stepZoom(currentZoom(), action);
  level = next;
  try { localStorage.setItem(KEY, String(next)); } catch { /* Storage may be unavailable. */ }
  listeners.forEach(listener => listener());
  void applyZoom(next);
}

function onKeyDown(event: KeyboardEvent) {
  // The design canvas claims the same shortcuts first.
  if (event.defaultPrevented) return;
  const action = zoomActionForKey(event);
  if (!action) return;
  event.preventDefault();
  changeZoom(action);
}

/** Wheel distance not yet turned into a level; its sign is the direction. */
let wheelTravel = 0;

/** One level at most per event, however large its delta. */
function zoomByWheel({ deltaY, deltaMode }: WheelEvent) {
  if (deltaY === 0) return;
  // Line and page deltas are small numbers that each stand for a whole notch.
  const distance = deltaMode === 0 ? deltaY : Math.sign(deltaY) * WHEEL_STEP;
  if (Math.sign(distance) !== Math.sign(wheelTravel)) wheelTravel = 0;
  wheelTravel += distance;
  if (Math.abs(wheelTravel) < WHEEL_STEP) return;
  const action = wheelTravel < 0 ? "in" : "out";
  wheelTravel = 0;
  if (stepZoom(currentZoom(), action) !== currentZoom()) changeZoom(action);
}

function onWheel(event: WheelEvent) {
  // The design canvas claims the wheel over its area first.
  if (!(event.ctrlKey || event.metaKey) || event.defaultPrevented) return;
  // Always prevented, or the webview magnifies the page itself. A touchpad pinch also arrives as Ctrl+wheel.
  event.preventDefault();
  if (isDesktopApp()) zoomByWheel(event);
}

/** Take over Ctrl/Cmd + wheel everywhere. In the desktop app, also apply the saved level and listen for the zoom shortcuts. */
export function installZoom(report: (reason: unknown) => void) {
  window.addEventListener("wheel", onWheel, { passive: false });
  if (!isDesktopApp()) return;
  reportError = report;
  window.addEventListener("keydown", onKeyDown);
  void applyZoom(currentZoom());
}
