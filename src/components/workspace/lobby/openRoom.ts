import { hub, type NewRoomProvider, type RoomInfo, type RoomPermissionMode } from "../../../lib/api";
import { fileToBase64, type PendingFile } from "../chat/useAttachments";
import { saveDraft } from "../chatDrafts";
import { rememberFolder } from "./FolderPicker";

/** Concrete destination of a room creation attempt. */
export type ResolvedTarget =
  | { readonly kind: "general" }
  | { readonly kind: "folder"; readonly path: string };

/** A room that was created but not opened yet, because a later step of the send failed. */
export interface PendingRoom {
  room: RoomInfo;
  target: ResolvedTarget;
  /** The team the room was created with, as JSON. */
  team: string;
  worktree: boolean;
  /** Attachment IDs by the local ID of the file. */
  uploaded: Map<string, number>;
  /** `unconfirmed`: the grant was requested and failed, but the Hub may still have applied it. */
  access: "auto" | "unconfirmed" | "full_access";
}

export type OpenFailure =
  // Set by the Lobby before it calls openRoom.
  | { kind: "folder" }
  | { kind: "agents" }
  | { kind: "uploads"; failed: { localId: string; name: string; error: string }[] }
  | { kind: "grant"; detail: string }
  | { kind: "other"; title: string; detail: string };

/** Delete a room the user has not seen, after they changed its folder or team. */
async function discardRoom({ room, access }: PendingRoom): Promise<OpenFailure | null> {
  try {
    await hub.deleteRoom(room.code);
  } catch (e) {
    // An empty room in Auto can stay in the sidebar. One that may have Full access must not.
    if (access !== "auto") {
      return {
        kind: "other",
        title: "The earlier room could not be removed",
        detail: `It may still have Full access, so nothing was sent. ${String(e)}`,
      };
    }
  }
  return null;
}

/** Make the room match the mode on screen. Nothing may be sent when this reports a failure. */
async function applyPermissionMode(pending: PendingRoom, mode: RoomPermissionMode): Promise<OpenFailure | null> {
  const { code } = pending.room;
  switch (mode) {
    case "full_access":
      if (pending.access === "full_access") return null;
      pending.access = "unconfirmed";
      try {
        await hub.setPermissionMode(code, "full_access", { confirmFullAccess: true });
      } catch (e) {
        return { kind: "grant", detail: String(e) };
      }
      pending.access = "full_access";
      return null;
    case "auto":
      if (pending.access === "auto") return null;
      try {
        await hub.clearFullAccess(code);
      } catch (e) {
        return { kind: "other", title: "Full access could not be turned off", detail: `Nothing was sent. ${String(e)}` };
      }
      pending.access = "auto";
      return null;
    default: {
      const unknown: never = mode;
      throw new Error(`Unknown permission mode: ${String(unknown)}`);
    }
  }
}

/** Upload the files that `uploaded` does not hold yet, and return those that failed. */
async function uploadFiles(code: string, files: PendingFile[], uploaded: PendingRoom["uploaded"]) {
  // One at a time; a failed upload does not stop the others.
  const failed: { localId: string; name: string; error: string }[] = [];
  for (const file of files) {
    if (uploaded.has(file.localId) || !("file" in file.source)) continue;
    try {
      const up = await hub.uploadFile(code, file.name, file.mime, await fileToBase64(file.source.file));
      uploaded.set(file.localId, up.id);
    } catch (e) {
      failed.push({ localId: file.localId, name: file.name, error: String(e) });
    }
  }
  return failed;
}

/** Send the task and its files. A failure means the room must not be shown yet. */
async function sendTask(code: string, text: string, fileIds: number[]): Promise<OpenFailure | null> {
  if (fileIds.length > 0) {
    try {
      await hub.say(code, text, fileIds);
    } catch (e) {
      return { kind: "other", title: "The task could not be sent", detail: String(e) };
    }
  } else if (text) {
    // Without files, a task that could not be sent waits in the room's composer.
    await hub.say(code, text).catch(() => saveDraft(code, text));
  }
  return null;
}

function sameTarget(a: ResolvedTarget, b: ResolvedTarget): boolean {
  if (a.kind !== b.kind) return false;
  switch (a.kind) {
    case "general":
      return true;
    case "folder":
      return b.kind === "folder" && a.path === b.path;
    default: {
      const unknown: never = a;
      return unknown;
    }
  }
}

/**
 * Create the room, set its permission, upload the files and send the task, in that order.
 * `pending` keeps the room and the uploads after a failure, so a retry neither creates a second
 * room nor uploads twice.
 */
export async function openRoom(
  pending: { current: PendingRoom | null },
  request: {
    target: ResolvedTarget;
    team: NewRoomProvider[];
    /** Give the room a Git worktree of its own. */
    worktree: boolean;
    mode: RoomPermissionMode;
    task: string;
    files: PendingFile[];
  },
): Promise<{ room: RoomInfo } | { failure: OpenFailure }> {
  const { target, team, mode, files } = request;
  const worktree = target.kind === "folder" && request.worktree;
  const teamKey = JSON.stringify(team);

  const kept = pending.current;
  if (kept && (!sameTarget(kept.target, target) || kept.team !== teamKey || kept.worktree !== worktree)) {
    const failure = await discardRoom(kept);
    if (failure) return { failure };
    pending.current = null;
  }

  if (!pending.current) {
    try {
      const folder = target.kind === "folder" ? target.path : null;
      const created = await hub.createLabelsRoom(folder, team, worktree);
      if (folder !== null) rememberFolder(folder);
      pending.current = { room: created, target, team: teamKey, worktree, uploaded: new Map(), access: "auto" };
    } catch (e) {
      return { failure: { kind: "other", title: "The room could not be created", detail: String(e) } };
    }
  }
  const current = pending.current;
  const { room, uploaded } = current;

  const permissionFailure = await applyPermissionMode(current, mode);
  if (permissionFailure) return { failure: permissionFailure };

  const failed = await uploadFiles(room.code, files, uploaded);
  if (failed.length > 0) return { failure: { kind: "uploads", failed } };

  const ids = files.map((file) => uploaded.get(file.localId)).filter((id): id is number => id !== undefined);
  const sendFailure = await sendTask(room.code, request.task.trim(), ids);
  if (sendFailure) return { failure: sendFailure };
  pending.current = null;
  return { room };
}
