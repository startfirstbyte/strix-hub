import { call, enc } from "./client.ts";
import type { Member } from "./members.ts";
import type { RoomPermissionMode } from "./permissions.ts";
import type { Provider } from "./providers.ts";

export type Mode = "review" | "auto";
export type RoomScope = "project" | "general";

export interface RoomInfo {
  id: number;
  code: string;
  name: string;
  goal: string;
  mode: Mode;
  permission_mode: RoomPermissionMode | null;
  project: string | null;
  folder: string | null;
  /** The project folder no longer exists on disk. Rooms without a folder report false. */
  folder_missing: boolean;
  /** License request number waiting for user approval. */
  pending_permissions: number;
  /** The room's own work folder in a Git worktree; `null` when it works in `folder`. */
  work_folder: string | null;
  /** The work folder is gone from disk. The project folder may still be there. */
  work_folder_missing: boolean;
  /** Project ID of the room (see permission rule); missing if the Hub has not yet paid. */
  project_id?: number | null;
  /** The user has the room in the top left of the menu. */
  pinned: boolean;
  /** True when the room is a General room without a project folder. */
  general?: boolean;
}

/** A project as the Hub stores it: a named working folder that groups rooms. */
export interface ProjectInfo {
  id: number;
  name: string;
  folder: string;
}

/** A saved user request that has not been delivered to this member. */
export interface QueuedRequest {
  member_id: number;
  label: string;
  reason: "queued" | "working" | "busy" | "retry" | "stopped" | "quota";
  /** When the quota resets, in Unix seconds; set only for `quota`. */
  retry_at: number | null;
  message_id: number;
  preview: string;
  /** The message can be answered now, beside the member's turns. */
  send_now: boolean;
  /** A read-only run is answering this message. */
  answering: boolean;
  /** A run replied, and the message still waits for a turn. */
  replied: boolean;
  /** The other room whose write turn the message waits for. */
  blocked_room?: string | null;
}

export interface RoomDetail {
  room: RoomInfo;
  base_permission_mode?: RoomPermissionMode | null;
  full_access_session?: boolean;
  full_access_eligible_member_ids?: number[];
  /** The member whose write turn still runs in an earlier permission mode. */
  outdated_mode_member_id?: number | null;
  /** The mode of that turn. `null` with a member means the settings before the room had a mode. */
  outdated_mode?: RoomPermissionMode | null;
  /** A Full access turn runs, so ending Full access stops it. */
  full_access_turn?: boolean;
  members: Member[];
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

/** What New Room needs to know about a folder. */
export interface FolderWorktree {
  /** A room made from this folder can have a worktree. */
  available: boolean;
  /** A room whose write turn runs in the folder's working tree. */
  busy_room: string | null;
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

/** What one model read and wrote in a room, over its finished turns. */
export interface RoomModelUsage {
  provider: Provider;
  /** `null` for a run that used the provider's default model and did not name it. */
  model: string | null;
  turns: number;
  /** Everything the model read: input, cache reads and cache writes. */
  input_tokens: number;
  /** The part of the input that came from the cache. */
  cached_tokens: number;
  output_tokens: number;
  /** API list price. `null` when it is unknown for any of the turns. */
  cost_usd: number | null;
}

/** Turns of a provider that left no token figures. */
export interface RoomUnmeasuredUsage {
  provider: Provider;
  turns: number;
}

export interface RoomUsage {
  models: RoomModelUsage[];
  unmeasured: RoomUnmeasuredUsage[];
}

export const roomsApi = {
  rooms: () => call<RoomInfo[]>("GET", "/rooms"),
  roomDefaults: (scope: RoomScope = "project") =>
    call<RoomDefaults>("GET", scope === "general" ? "/room-defaults?scope=general" : "/room-defaults"),
  createLabelsRoom: (folder: string | null, providers: NewRoomProvider[], worktree = false) =>
    call<RoomInfo>("POST", "/rooms", { folder, providers, worktree }),
  folderWorktree: (folder: string) =>
    call<FolderWorktree>("GET", `/folders/worktree?path=${enc(folder)}`),
  room: (code: string) =>
    call<RoomDetail>("GET", `/rooms/${enc(code)}`),
  roomUsage: (code: string) => call<RoomUsage>("GET", `/rooms/${enc(code)}/usage`),
  setPinned: (code: string, pinned: boolean) => call("POST", `/rooms/${enc(code)}/pin`, { pinned }),
  renameRoom: (code: string, name: string) => call<RoomInfo>("POST", `/rooms/${enc(code)}/name`, { name }),
  deleteRoom: (code: string) => call("DELETE", `/rooms/${enc(code)}`),
  updateProject: (id: number, change: { name?: string; folder?: string }) =>
    call<ProjectInfo>("POST", `/projects/${id}`, change),
  deleteProject: (id: number) => call<{ deleted_rooms: number }>("DELETE", `/projects/${id}`),
};
