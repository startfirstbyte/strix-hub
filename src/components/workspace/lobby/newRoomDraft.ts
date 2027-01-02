// The New room setup, kept outside React so leaving the screen loses nothing. It lasts while the app runs.
// The typed task is stored in chatDrafts, and a Full access confirmation is deliberately not kept.
import type { Provider } from "../../../lib/api";
import type { PendingFile } from "../chat/useAttachments";
import type { OpenFailure, PendingRoom } from "./openRoom";

/** `notice` reports a problem that opening the room again would not solve, so it is only dismissed. */
export type LobbyFailure = OpenFailure | { kind: "notice"; title: string; detail: string };

/** Where the new room will open: the last used folder, General chat without a folder, or an explicit folder. */
export type NewRoomTarget =
  | { readonly kind: "default" }
  | { readonly kind: "general" }
  | { readonly kind: "folder"; readonly path: string };

export interface NewRoomDraft {
  /** Explicit room destination so General never falls back to the last used folder. */
  readonly target: NewRoomTarget;
  readonly worktree: boolean;
  /** Null until the user changes the team. */
  readonly choice: { providers: Provider[]; master: Provider | null } | null;
  /** Files wait here: a room has to exist before a file can be uploaded to it. */
  readonly files: PendingFile[];
  readonly failure: LobbyFailure | null;
  /** A room is being opened, so a second one must not start. */
  readonly opening: boolean;
}

const EMPTY_DRAFT: NewRoomDraft = {
  target: { kind: "default" }, worktree: false, choice: null, files: [], failure: null, opening: false,
};
let draft = EMPTY_DRAFT;
const listeners = new Set<() => void>();

/** A failed send keeps the room and the uploads, so a retry does not create a second room or upload twice. */
export const pendingRoom: { current: PendingRoom | null } = { current: null };
/** Rooms the user opened while a send was in flight. One may be the room that send is still creating. */
const openedInFlight = new Set<string>();

export function newRoomDraft(): NewRoomDraft {
  return draft;
}

export function subscribeNewRoomDraft(listener: () => void) {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}

export function updateNewRoomDraft(change: Partial<NewRoomDraft> | ((old: NewRoomDraft) => Partial<NewRoomDraft>)) {
  draft = { ...draft, ...(typeof change === "function" ? change(draft) : change) };
  [...listeners].forEach((listener) => listener());
}

export function removeNewRoomFiles(localIds: ReadonlySet<string>) {
  draft.files.forEach((file) => {
    if (localIds.has(file.localId) && file.previewUrl) URL.revokeObjectURL(file.previewUrl);
  });
  updateNewRoomDraft((old) => {
    const files = old.files.filter((file) => !localIds.has(file.localId));
    if (old.failure?.kind !== "uploads") return { files };
    const failed = old.failure.failed.filter((file) => !localIds.has(file.localId));
    return { files, failure: failed.length > 0 ? { kind: "uploads", failed } : null };
  });
}

/** The room was opened: the next one starts from the defaults again. */
export function completeNewRoom(sent: readonly PendingFile[]) {
  removeNewRoomFiles(new Set(sent.map((file) => file.localId)));
  updateNewRoomDraft({ target: { kind: "default" }, worktree: false, choice: null, failure: null });
}

/**
 * The user has seen this room, or it is gone. A retry must not reuse it, and above all must not
 * delete it as an unopened room when the folder or the team changes.
 */
export function forgetPendingRoom(code: string) {
  if (draft.opening) openedInFlight.add(code);
  if (pendingRoom.current?.room.code === code) pendingRoom.current = null;
}

/** The room list can lag behind creation, so a deleted project is also matched on the pending room itself. */
export function forgetPendingProjectRoom(projectId: number) {
  const room = pendingRoom.current?.room;
  if (room?.project_id === projectId) forgetPendingRoom(room.code);
}

export function finishOpening() {
  if (pendingRoom.current && openedInFlight.has(pendingRoom.current.room.code)) pendingRoom.current = null;
  openedInFlight.clear();
  updateNewRoomDraft({ opening: false });
}

/** For tests: module state outlives a mounted Lobby. */
export function resetNewRoomDraft() {
  removeNewRoomFiles(new Set(draft.files.map((file) => file.localId)));
  pendingRoom.current = null;
  openedInFlight.clear();
  updateNewRoomDraft(EMPTY_DRAFT);
}
