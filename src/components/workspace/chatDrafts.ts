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

export function pruneDrafts(openCodes: string[]) {
  const open = new Set(openCodes);
  for (const code of revisions.keys()) {
    if (!open.has(code)) revisions.delete(code);
  }

  try {
    const stale: string[] = [];
    for (let i = 0; i < localStorage.length; i++) {
      const key = localStorage.key(i);
      if (key === "strix.models" || (key?.startsWith(DRAFT_PREFIX) && !open.has(key.slice(DRAFT_PREFIX.length)))) {
        stale.push(key);
      }
    }
    stale.forEach((key) => localStorage.removeItem(key));
  } catch {
    // A blocked storage API does not affect room navigation.
  }
}
