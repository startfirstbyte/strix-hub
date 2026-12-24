import { useQuery } from "@tanstack/react-query";
import { hub, type QueuedRequest, type RoomInfo } from "../../../lib/api";

/** How to open a worktree room for this project, while a message waits for another room. */
export function useWorktreeOffer(
  info: RoomInfo | undefined,
  queued: readonly QueuedRequest[] | undefined,
  open: ((folder: string) => void) | undefined,
) {
  // A worktree room has a folder of its own: another worktree would not end its wait.
  const folder = info && !info.work_folder ? info.folder : null;
  const blocked = queued?.some((request) => request.reason === "busy" && request.blocked_room) ?? false;
  const found = useQuery({
    queryKey: ["folderWorktree", folder],
    queryFn: () => hub.folderWorktree(folder ?? ""),
    enabled: blocked && folder !== null && open !== undefined,
    retry: false,
  });
  if (!folder || !open || !found.data?.available) return undefined;
  return () => open(folder);
}
