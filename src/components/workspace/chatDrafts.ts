import { SIDE_PANELS_PREFIX } from "../../lib/viewMemory.ts";

const DRAFT_PREFIX = "strix.draft.";
const draftKey = (code: string) => `${DRAFT_PREFIX}${code}`;
const revisions = new Map<string, symbol>();

function readDraft(code: string): string | undefined {
  try {
    return localStorage.getItem(draftKey(code)) ?? "";
  } catch {
    return undefined;
  }
}

export function loadDraft(code: string): string {
  return readDraft(code) ?? "";
}

export function saveDraft(code: string, text: string) {
  revisions.set(code, Symbol());
  try {
    if (text) localStorage.setItem(draftKey(code), text);
    else localStorage.removeItem(draftKey(code));
  } catch {
    // The composer still holds the draft when local storage is unavailable.
  }
}

export function clearSentDraft(code: string) {
  const revision = revisions.get(code);
  const stored = readDraft(code);
  return () => {
    if (revisions.get(code) !== revision || readDraft(code) !== stored) return false;
    saveDraft(code, "");
    return true;
  };
}

/** Forget what was stored for rooms that are gone: their drafts and their open side panels. */
export function pruneDrafts(openCodes: string[]) {
  const open = new Set(openCodes);
  for (const code of revisions.keys()) {
    if (!open.has(code)) revisions.delete(code);
  }

  try {
    const stale: string[] = [];
    for (let i = 0; i < localStorage.length; i++) {
      const key = localStorage.key(i);
      const prefix = [DRAFT_PREFIX, SIDE_PANELS_PREFIX].find((start) => key?.startsWith(start));
      if (key === "strix.models" || (key && prefix && !open.has(key.slice(prefix.length)))) {
        stale.push(key);
      }
    }
    stale.forEach((key) => localStorage.removeItem(key));
  } catch {
    // A blocked storage API does not affect room navigation.
  }
}

// Not under the draft prefix: pruneDrafts deletes drafts of unknown rooms.
const NEW_ROOM_TASK_KEY = "strix.newRoomTask";

export function loadNewRoomTask(): string {
  try {
    return localStorage.getItem(NEW_ROOM_TASK_KEY) ?? "";
  } catch {
    return "";
  }
}

export function saveNewRoomTask(text: string) {
  try {
    if (text) localStorage.setItem(NEW_ROOM_TASK_KEY, text);
    else localStorage.removeItem(NEW_ROOM_TASK_KEY);
  } catch {
    // The Lobby still holds the task when local storage is unavailable.
  }
}
