import assert from "node:assert/strict";
import test from "node:test";
import { clearSentDraft, loadDraft, loadNewRoomTask, pruneDrafts, saveDraft, saveNewRoomTask } from "./chatDrafts.ts";

function useStorage(restore) {
  const previous = Object.getOwnPropertyDescriptor(globalThis, "localStorage");
  const storage = new Map();
  Object.defineProperty(globalThis, "localStorage", {
    configurable: true,
    value: {
      getItem: (key) => storage.get(key) ?? null,
      setItem: (key, value) => storage.set(key, value),
      removeItem: (key) => storage.delete(key),
    },
  });
  restore(() => {
    if (previous) Object.defineProperty(globalThis, "localStorage", previous);
    else delete globalThis.localStorage;
  });
  return storage;
}

test("clears an unchanged legacy draft after a successful send", (context) => {
  const storage = useStorage(context.after.bind(context));
  storage.set("strix.draft.alpha", "Previous draft");
  assert.equal(clearSentDraft("alpha")(), true);
  assert.equal(loadDraft("alpha"), "");
});

test("keeps a draft edited during a send, even when the text is identical", (context) => {
  useStorage(context.after.bind(context));
  saveDraft("beta", "New draft");
  const clear = clearSentDraft("beta");
  saveDraft("beta", "");
  saveDraft("beta", "New draft");
  assert.equal(clear(), false);
  assert.equal(loadDraft("beta"), "New draft");
});

test("forgets the drafts and side panels of closed rooms only", (context) => {
  const storage = useStorage(context.after.bind(context));
  Object.defineProperty(globalThis.localStorage, "length", { get: () => storage.size });
  globalThis.localStorage.key = (index) => [...storage.keys()][index] ?? null;
  for (const code of ["open", "closed"]) {
    storage.set(`strix.draft.${code}`, "text");
    storage.set(`strix.sidePanels.${code}`, '["info"]');
  }
  storage.set("strix.lastRoom", "open");
  pruneDrafts(["open"]);
  assert.deepEqual([...storage.keys()], ["strix.draft.open", "strix.sidePanels.open", "strix.lastRoom"]);
});

test("neither stores nor restores text too long to open the window with", (context) => {
  const storage = useStorage(context.after.bind(context));
  const huge = "x".repeat(2_000_000);
  storage.set("strix.draft.gamma", huge);
  storage.set("strix.newRoomTask", huge);
  assert.equal(loadDraft("gamma"), "");
  assert.equal(loadNewRoomTask(), "");

  saveDraft("gamma", "Short");
  const clear = clearSentDraft("gamma");
  saveDraft("gamma", huge);
  saveNewRoomTask(huge);
  assert.equal(storage.size, 0);
  assert.equal(clear(), false);
  assert.equal(clearSentDraft("gamma")(), true);
});
