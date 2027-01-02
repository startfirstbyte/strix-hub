import { SIDE_PANELS_PREFIX } from "../../lib/viewMemory.ts";

const DRAFT_PREFIX = "strix.draft.";
const draftKey = (code: string) => `${DRAFT_PREFIX}${code}`;
/** Restoring a draft of megabytes freezes the window on every start, so a longer one is not kept. */
const MAX_STORED_CHARS = 100_000;
const revisions = new Map<string, symbol>();

/** Text over the limit, which an earlier version may have stored, reads as empty. */
function readStored(key: string): string {
  const text = localStorage.getItem(key) ?? "";
  return text.length > MAX_STORED_CHARS ? "" : text;
}

function writeStored(key: string, text: string) {
  if (text && text.length <= MAX_STORED_CHARS) localStorage.setItem(key, text);
  else localStorage.removeItem(key);
}

function readDraft(code: string): string | undefined {
  try {
    return readStored(draftKey(code));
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
    writeStored(draftKey(code), text);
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
    return readStored(NEW_ROOM_TASK_KEY);
  } catch {
    return "";
  }
}

export function saveNewRoomTask(text: string) {
  try {
    writeStored(NEW_ROOM_TASK_KEY, text);
  } catch {
    // The Lobby still holds the task when local storage is unavailable.
  }
}
