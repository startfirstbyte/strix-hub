// Where the user was, kept in local storage so the next launch opens there. No runtime imports,
// so `node --test` can load modules that use it. Blocked storage only means nothing is remembered.
const LAST_ROOM_KEY = "strix.lastRoom";
const SIDEBAR_KEY = "strix.sidebarOpen";
export const SIDE_PANELS_PREFIX = "strix.sidePanels.";

function read(key: string): string | null {
  try {
    return localStorage.getItem(key);
  } catch {
    return null;
  }
}

/** `null` removes the key. */
function write(key: string, value: string | null) {
  try {
    if (value === null) localStorage.removeItem(key);
    else localStorage.setItem(key, value);
  } catch {
    // The screen keeps its state when local storage is unavailable.
  }
}

export function loadLastRoom(): string | null {
  return read(LAST_ROOM_KEY) || null;
}

export function saveLastRoom(code: string | null) {
  write(LAST_ROOM_KEY, code);
}

export function loadSidebarOpen(): boolean {
  return read(SIDEBAR_KEY) !== "false";
}

export function saveSidebarOpen(open: boolean) {
  write(SIDEBAR_KEY, String(open));
}

/** The stored value is not validated; see `parseOpenedPanels`. */
export function loadSidePanels(code: string): unknown {
  try {
    return JSON.parse(read(SIDE_PANELS_PREFIX + code) ?? "[]") as unknown;
  } catch {
    return [];
  }
}

export function saveSidePanels(code: string, opened: readonly string[]) {
  write(SIDE_PANELS_PREFIX + code, opened.length > 0 ? JSON.stringify(opened) : null);
}

/** The last room may be what crashed the screen: do not reopen it at launch, nor its panels later. */
export function forgetCrashedRoom() {
  const code = loadLastRoom();
  if (code) saveSidePanels(code, []);
  saveLastRoom(null);
}
