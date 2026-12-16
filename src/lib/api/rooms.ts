import { call, enc } from "./client.ts";
import type { Member } from "./members.ts";
import type { PermissionModeMessages, RoomPermissionMode } from "./permissions.ts";
import type { Provider } from "./providers.ts";
import type { Handoff } from "./tasks.ts";

export type Mode = "review" | "auto";

export interface RoomInfo {
  id: number;
  code: string;
  name: string;
  goal: string;
  mode: Mode;
  permission_mode: RoomPermissionMode | null;
  flow: "roles" | "labels";
  project: string | null;
  folder: string | null;
  /** License request number waiting for user approval. */
  pending_permissions: number;
  /** Project ID of the room (see permission rule); missing if the Hub has not yet paid. */
  project_id?: number | null;
  /** The user has the room in the top left of the menu. */
  pinned: boolean;
}

/** A saved user request that has not started: `busy` = another agent is editing, `retry` = waiting after a failed turn. */
export interface QueuedRequest {
  member_id: number;
  label: string;
  reason: "busy" | "retry";
  message_id: number;
  preview: string;
}

export interface RoomDetail {
  room: RoomInfo;
  base_permission_mode?: RoomPermissionMode | null;
  full_access_session?: boolean;
  full_access_eligible_member_ids?: number[];
  members: Member[];
  handoffs: Handoff[];
  permission_mode_limits: PermissionModeMessages;
  memory_pause?: MemoryPause | null;
  queued?: QueuedRequest[];
}

export interface NewRoomProvider {
  provider: Provider;
  master: boolean;
  label_ids: number[];
  model: string | null;
  effort: string | null;
}

export interface RoomDefaultProvider {
  provider: Provider;
  enabled: boolean;
  master: boolean;
  label_ids: number[];
  model: string | null;
  effort: string | null;
}

export interface RoomDefaults {
  from_room: { name: string } | null;
  providers: RoomDefaultProvider[];
}

/** Machine without RAM: The Strix pauses to open up until the free RAM reaches `resume_percent`. */
export interface MemoryPause {
  free_percent: number;
  resume_percent: number;
}

export const roomsApi = {
  rooms: () => call<RoomInfo[]>("GET", "/rooms"),
  createRoom: (goal: string, folder: string | null, mode: Mode) =>
    call<RoomInfo>("POST", "/rooms", { goal, folder, mode }),
  roomDefaults: () => call<RoomDefaults>("GET", "/room-defaults"),
  createLabelsRoom: (folder: string, providers: NewRoomProvider[]) =>
    call<RoomInfo>("POST", "/rooms", { folder, providers }),
  room: (code: string) =>
    call<RoomDetail>("GET", `/rooms/${enc(code)}`),
  setPinned: (code: string, pinned: boolean) => call("POST", `/rooms/${enc(code)}/pin`, { pinned }),
  renameRoom: (code: string, name: string) => call<RoomInfo>("POST", `/rooms/${enc(code)}/name`, { name }),
  deleteRoom: (code: string) => call("DELETE", `/rooms/${enc(code)}`),
};
