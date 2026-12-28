/**
 * Unsent attachments and the send in flight of each room. They live outside React so that they survive
 * leaving the room, and only in memory, so they are gone after an app restart.
 */
import type { PendingFile, ReadyFile } from "./useAttachments";

/** Each running upload holds its whole file in memory as base64, several times over on the way to the Hub. */
const UPLOAD_CONCURRENCY = 2;

export type AttachmentDraft = { readonly pending: readonly PendingFile[]; readonly sending: boolean };

export type AttachmentDraftEvent =
  | { kind: "uploadDiscarded" }
  | { kind: "sent"; hasAttachments: boolean; draftCleared: boolean }
  | { kind: "sendFailed"; error: string };

type RoomDraft = ReturnType<typeof createRoomDraft>;

const EMPTY_DRAFT: AttachmentDraft = { pending: [], sending: false };
const rooms = new Map<string, RoomDraft>();
const changeListeners = new Set<() => void>();
// Kept apart from the rooms: a mounted chat stays subscribed when its room is dropped.
const eventListeners = new Map<string, Set<(event: AttachmentDraftEvent) => void>>();

function notifyChange() {
  [...changeListeners].forEach((listener) => listener());
}

/** Run queued tasks, at most `limit` at once, in the order they were queued. Tasks must not reject. */
function createQueue(limit: number) {
  const waiting: (() => Promise<void>)[] = [];
  let running = 0;
  function start() {
    while (running < limit) {
      const task = waiting.shift();
      if (!task) return;
      running += 1;
      void task().finally(() => {
        running -= 1;
        start();
      });
    }
  }
  return (task: () => Promise<void>) => {
    waiting.push(task);
    start();
  };
}

/**
 * The state of one room. Async work keeps the object it started with: once the room is dropped that object
 * is empty and ignores writes, so a late result cannot bring the room back.
 */
function createRoomDraft() {
  let snapshot = EMPTY_DRAFT;
  let dropped = false;

  function update(change: Partial<AttachmentDraft>) {
    if (dropped) return;
    snapshot = { ...snapshot, ...change };
    notifyChange();
  }

  return {
    queueUpload: createQueue(UPLOAD_CONCURRENCY),
    get snapshot() {
      return snapshot;
    },
    get dropped() {
      return dropped;
    },
    find(localId: string) {
      return snapshot.pending.find((file) => file.localId === localId);
    },
    add(files: PendingFile[]) {
      update({ pending: [...snapshot.pending, ...files] });
    },
    /** Does nothing when the file has been removed. */
    replace(next: PendingFile) {
      update({ pending: snapshot.pending.map((file) => (file.localId === next.localId ? next : file)) });
    },
    remove(localIds: Set<string>) {
      snapshot.pending.forEach((file) => {
        if (localIds.has(file.localId) && file.previewUrl) URL.revokeObjectURL(file.previewUrl);
      });
      update({ pending: snapshot.pending.filter((file) => !localIds.has(file.localId)) });
    },
    setSending(sending: boolean) {
      update({ sending });
    },
    drop() {
      snapshot.pending.forEach((file) => {
        if (file.previewUrl) URL.revokeObjectURL(file.previewUrl);
      });
      snapshot = EMPTY_DRAFT;
      dropped = true;
    },
  };
}

export function roomDraft(code: string): RoomDraft {
  let room = rooms.get(code);
  if (!room) {
    room = createRoomDraft();
    rooms.set(code, room);
  }
  return room;
}

/** The current snapshot, for `useSyncExternalStore`. Does not create the room. */
export function attachmentDraft(code: string): AttachmentDraft {
  return rooms.get(code)?.snapshot ?? EMPTY_DRAFT;
}

export function subscribeAttachmentDrafts(listener: () => void) {
  changeListeners.add(listener);
  return () => {
    changeListeners.delete(listener);
  };
}

export function onAttachmentDraftEvent(code: string, listener: (event: AttachmentDraftEvent) => void) {
  const listeners = eventListeners.get(code) ?? new Set();
  eventListeners.set(code, listeners.add(listener));
  return () => {
    listeners.delete(listener);
  };
}

/** Tell the mounted chat of a room, if there is one. */
export function emitAttachmentDraftEvent(code: string, event: AttachmentDraftEvent) {
  [...(eventListeners.get(code) ?? [])].forEach((listener) => listener(event));
}

/** Mark the room as sending. Returns `null` while a send is already in flight. */
export function beginSend(code: string) {
  const room = roomDraft(code);
  if (room.snapshot.sending) return null;
  room.setSending(true);
  return {
    succeed(sent: ReadyFile[], draftCleared: boolean) {
      if (room.dropped) return;
      room.remove(new Set(sent.map((file) => file.localId)));
      room.setSending(false);
      emitAttachmentDraftEvent(code, { kind: "sent", hasAttachments: sent.length > 0, draftCleared });
    },
    fail(error: string) {
      if (room.dropped) return;
      room.setSending(false);
      emitAttachmentDraftEvent(code, { kind: "sendFailed", error });
    },
  };
}

/** Forget rooms that are gone. Their uploaded copies are left alone: the Hub cleans up a deleted room. */
export function pruneAttachmentDrafts(openCodes: string[]) {
  const open = new Set(openCodes);
  for (const [code, room] of rooms) {
    if (open.has(code)) continue;
    room.drop();
    rooms.delete(code);
  }
  notifyChange();
}
