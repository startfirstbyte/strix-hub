import { hub } from "../lib/api";
import { useHubQuery } from "./hubQueries";

const POLL_MS = 15_000;

/** Token usage of a room by model. It is read while `enabled` (the usage popover is open) and polled slowly. */
export function useRoomUsage(code: string | undefined, enabled: boolean) {
  const room = code ?? "";
  return useHubQuery(["room", room, "usage"], () => hub.roomUsage(room), POLL_MS, {
    enabled: enabled && code !== undefined,
  });
}
