import { hub, type Env, type Member, type RoomInfo } from "../../../lib/api";
import { HIDDEN_CRITICAL_POLL_MS, useHubQuery } from "../../../stores/hubQueries";
import type { ChatEvent } from "../Chat";

const EMPTY_MEMBERS: Member[] = [];

type Read = { error: string | null };

/** The failed reads the chat names, since what it shows may then be missing or stale. */
function loadErrorsOf(permissions: Read, room: Read, files: Read): string[] {
  return [
    ...(permissions.error ? [`Could not load permission requests: ${permissions.error}`] : []),
    ...(room.error ? [`Could not refresh the room: ${room.error}`] : []),
    ...(files.error ? [`Could not load files: ${files.error}`] : []),
  ];
}

/** The project of the room: as the environment reports it, else as the room does. */
const projectIdOf = (env: Env | null, info: RoomInfo | undefined) => env?.project_id ?? info?.project_id ?? null;

/** What one room reads from the Hub, what follows from it, and what a change in the chat reads again. */
export function useRoomData(code: string) {
  const roomKey = ["room", code, "detail"];
  const room = useHubQuery(roomKey, () => hub.room(code), 3000);
  const env = useHubQuery(["room", code, "env"], () => hub.env(code), 8000);
  const files = useHubQuery(["room", code, "files"], () => hub.files(code), 5000);
  const permissions = useHubQuery(["room", code, "permissions"], () => hub.permissions(code), 2000, {
    hidden: HIDDEN_CRITICAL_POLL_MS,
  });

  function handleChatEvent(event: ChatEvent) {
    if (event.kind !== "uploadDiscarded") void room.reload();
    if (event.kind === "uploadDiscarded" || (event.kind === "messageSent" && event.hasAttachments)) {
      void files.reload();
    }
  }

  function handlePermissionDecided() {
    void room.reload();
    void env.reload();
    return permissions.reload();
  }

  const info = room.data?.room;
  const agents = room.data?.members ?? EMPTY_MEMBERS;

  return {
    roomKey, room, env, files, permissions, handleChatEvent, handlePermissionDecided, info, agents,
    activeAgents: agents.filter((m) => m.status !== "removed"),
    // Where this room's files are, so a path in its worktree opens too.
    folder: info?.work_folder ?? info?.folder ?? null,
    queued: room.data?.queued,
    memoryPause: room.data?.memory_pause,
    projectId: projectIdOf(env.data, info),
    canvasVersion: env.data?.canvas_version ?? 0,
    loadErrors: loadErrorsOf(permissions, room, files),
  };
}
