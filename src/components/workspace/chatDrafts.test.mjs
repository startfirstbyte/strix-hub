import assert from "node:assert/strict";
import test from "node:test";
import { clearSentDraft, loadDraft, saveDraft } from "./chatDrafts.ts";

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
