import assert from "node:assert/strict";
import { registerHooks } from "node:module";
import { test } from "node:test";
import { notifyManager, QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { parseHTML } from "linkedom";
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { hub } from "../../lib/api.ts";
import { useHubQuery } from "../../stores/hubQueries.ts";

// Node's TypeScript runner requires extensions on relative imports.
const hookUrl = new URL("./useProviderChanges.ts", import.meta.url).href;
const resolver = registerHooks({
  resolve(specifier, context, nextResolve) {
    const isHubImport = context.parentURL === hookUrl && specifier === "../../lib/api";
    return nextResolve(isHubImport ? "../../lib/api.ts" : specifier, context);
  },
});
const { useProviderChanges } = await import(hookUrl).finally(() => resolver.deregister());

const MEMBER_ID = 7;
const INITIAL_LABEL = 1;
const EDITED_LABEL = 2;
const NEW_LABEL = 3;
const ROOM_CODE = "test-room";
const ROOM_KEY = ["room", ROOM_CODE, "detail"];

function roomSnapshot(...labelIds) {
  return {
    members: [{
      id: MEMBER_ID,
      status: "active",
      labels: labelIds.map((id) => ({ id })),
    }],
  };
}

async function mountChanges(t, { resolveInitialRead = true } = {}) {
  const { window } = parseHTML("<html><body><div id='root'></div></body></html>");
  const previousWindow = globalThis.window;
  const previousActEnvironment = globalThis.IS_REACT_ACT_ENVIRONMENT;
  globalThis.window = window;
  globalThis.IS_REACT_ACT_ENVIRONMENT = true;

  const client = new QueryClient();
  notifyManager.setScheduler(queueMicrotask);
  const root = createRoot(window.document.getElementById("root"));
  t.after(async () => {
    try {
      await act(async () => root.unmount());
    } finally {
      client.clear();
      notifyManager.setScheduler((callback) => setTimeout(callback, 0));
      globalThis.window = previousWindow;
      globalThis.IS_REACT_ACT_ENVIRONMENT = previousActEnvironment;
    }
  });

  const reads = [];
  const load = () => {
    const read = Promise.withResolvers();
    reads.push(read);
    return read.promise;
  };
  const reloadRelated = t.mock.fn();
  const updateLabels = t.mock.method(hub, "updateMemberLabels", async () => {});
  let room;
  let changes;
  function Harness() {
    room = useHubQuery(ROOM_KEY, load, 60_000);
    changes = useProviderChanges(ROOM_CODE, room, reloadRelated);
    return null;
  }

  const showRoom = (open) => act(async () => {
    root.render(createElement(QueryClientProvider, { client }, open ? createElement(Harness) : null));
  });
  await showRoom(true);
  if (resolveInitialRead) {
    await act(async () => reads[0].resolve(roomSnapshot(INITIAL_LABEL)));
  }
  return {
    reads,
    reloadRelated,
    showRoom,
    get room() { return room; },
    get changes() { return changes; },
    writes: () => updateLabels.mock.calls.map(({ arguments: args }) => args),
    editLabels: () => changes.run(() => hub.updateMemberLabels(MEMBER_ID, [EDITED_LABEL])),
    addExistingLabel: () => changes.toggleLabel(MEMBER_ID, NEW_LABEL),
    updateLabels,
    assignLabel: () => changes.assignLabel(MEMBER_ID, NEW_LABEL),
  };
}

test("assigns a newly created label after the preceding edit's room read", async (t) => {
  const h = await mountChanges(t);
  const edit = Promise.withResolvers();
  h.updateLabels.mock.mockImplementationOnce(() => edit.promise);
  await act(async () => h.editLabels());
  await act(async () => h.assignLabel());

  assert.equal(h.changes.busy, true);
  assert.equal(h.reads.length, 1);
  assert.deepEqual(h.writes(), [[MEMBER_ID, [EDITED_LABEL]]]);

  await act(async () => edit.resolve());
  assert.deepEqual(h.writes(), [[MEMBER_ID, [EDITED_LABEL]]]);
  await act(async () => h.reads[1].resolve(roomSnapshot(EDITED_LABEL)));
  assert.deepEqual(h.writes(), [[MEMBER_ID, [EDITED_LABEL]], [MEMBER_ID, [EDITED_LABEL, NEW_LABEL]]]);
  assert.equal(h.changes.busy, true);

  const finalRoom = roomSnapshot(EDITED_LABEL, NEW_LABEL);
  await act(async () => h.reads[2].resolve(finalRoom));
  assert.deepEqual(h.room.data, finalRoom);
  assert.equal(h.changes.busy, false);
});

test("starts a fresh post-write room read while the first room read is still pending", async (t) => {
  const h = await mountChanges(t, { resolveInitialRead: false });
  await act(async () => h.editLabels());
  assert.equal(h.reads.length, 2);

  await act(async () => h.reads[0].resolve(roomSnapshot(INITIAL_LABEL)));
  assert.equal(h.room.data, null);
  assert.equal(h.changes.busy, true);

  const editedRoom = roomSnapshot(EDITED_LABEL);
  await act(async () => h.reads[1].resolve(editedRoom));
  assert.deepEqual(h.room.data, editedRoom);
  assert.equal(h.changes.busy, false);
});

test("a newer room read unlocks provider edits while a stale read is still pending", async (t) => {
  const h = await mountChanges(t);
  await act(async () => h.editLabels());
  let applied;
  await act(async () => {
    void h.room.reload().then((result) => { applied = result; });
  });
  assert.equal(h.changes.busy, true);

  const editedRoom = roomSnapshot(EDITED_LABEL);
  await act(async () => h.reads[2].resolve(editedRoom));
  assert.equal(applied, true);
  assert.equal(h.changes.busy, false);
  assert.deepEqual(h.room.data, editedRoom);
  assert.equal(h.reloadRelated.mock.callCount(), 1);

  await act(async () => h.reads[1].resolve(roomSnapshot(INITIAL_LABEL)));
  assert.deepEqual(h.room.data, editedRoom);
  assert.equal(h.reloadRelated.mock.callCount(), 1);
});

test("keeps a reopened room locked until the post-write snapshot arrives", async (t) => {
  const h = await mountChanges(t);
  await act(async () => h.editLabels());
  await h.showRoom(false);
  await h.showRoom(true);

  assert.deepEqual(h.room.data, roomSnapshot(INITIAL_LABEL));
  assert.equal(h.changes.busy, true);
  await act(async () => h.addExistingLabel());
  assert.deepEqual(h.writes(), [[MEMBER_ID, [EDITED_LABEL]]]);

  await act(async () => h.reads[1].resolve(roomSnapshot(EDITED_LABEL)));
  assert.equal(h.changes.busy, false);
  await act(async () => h.addExistingLabel());
  assert.deepEqual(h.writes(), [[MEMBER_ID, [EDITED_LABEL]], [MEMBER_ID, [EDITED_LABEL, NEW_LABEL]]]);
  await act(async () => h.reads[2].resolve(roomSnapshot(EDITED_LABEL, NEW_LABEL)));
});

test("retries the post-write read after leaving while a write is still pending", async (t) => {
  const h = await mountChanges(t);
  const edit = Promise.withResolvers();
  h.updateLabels.mock.mockImplementationOnce(() => edit.promise);
  await act(async () => h.editLabels());
  await h.showRoom(false);
  await h.showRoom(true);
  assert.equal(h.changes.busy, true);

  await act(async () => edit.resolve());
  await act(async () => h.reads[1].resolve(roomSnapshot(INITIAL_LABEL)));
  assert.equal(h.changes.busy, true);
  await act(async () => h.reads[2].reject(new Error("Room unavailable")));
  assert.match(h.changes.error, /Changes were saved/);

  await act(async () => { void h.changes.retry(); });
  await act(async () => h.reads[3].resolve(roomSnapshot(EDITED_LABEL)));
  assert.equal(h.changes.busy, false);
  assert.deepEqual(h.room.data, roomSnapshot(EDITED_LABEL));
  assert.deepEqual(h.writes(), [[MEMBER_ID, [EDITED_LABEL]]]);
});

test("retries a failed room read without replaying the edit and resumes queued label assignment", async (t) => {
  const h = await mountChanges(t);
  await act(async () => h.editLabels());
  await act(async () => h.assignLabel());
  await act(async () => h.reads[1].reject(new Error("Room unavailable")));

  assert.equal(h.changes.busy, true);
  assert.match(h.changes.error, /Changes were saved/);
  assert.match(h.room.error, /Room unavailable/);
  assert.equal(h.reloadRelated.mock.callCount(), 0);

  await act(async () => { void h.changes.retry(); });
  assert.deepEqual(h.writes(), [[MEMBER_ID, [EDITED_LABEL]]]);
  assert.equal(h.changes.busy, true);
  assert.equal(h.changes.retry, null);

  await act(async () => h.reads[2].resolve(roomSnapshot(EDITED_LABEL)));
  assert.deepEqual(h.writes(), [[MEMBER_ID, [EDITED_LABEL]], [MEMBER_ID, [EDITED_LABEL, NEW_LABEL]]]);
  assert.equal(h.changes.busy, true);

  const finalRoom = roomSnapshot(EDITED_LABEL, NEW_LABEL);
  await act(async () => h.reads[3].resolve(finalRoom));
  assert.deepEqual(h.room.data, finalRoom);
  assert.equal(h.changes.error, null);
  assert.equal(h.changes.busy, false);
  assert.equal(h.reloadRelated.mock.callCount(), 2);
});
