import { useState } from "react";
import type { NewRoomProvider, Provider, RoomPermissionMode } from "../../../lib/api";

/** The Full access confirmation of the New room screen, which holds for one folder and the writers it named. */
export function useFullAccessGrant(folder: string | null, team: NewRoomProvider[] | null) {
  // Full access is confirmed for one folder and named writers. Null means Auto.
  const [grant, setGrant] = useState<{ folder: string | null; writers: Provider[] } | null>(null);
  const [accessReset, setAccessReset] = useState(false);

  // A new folder or a new writer was not part of the confirmation, so it goes back to Auto.
  if (grant) {
    const writers = team?.map((row) => row.provider);
    if (grant.folder !== folder || writers?.some((id) => !grant.writers.includes(id))) {
      setGrant(null);
      setAccessReset(true);
    } else if (writers && grant.writers.some((id) => !writers.includes(id))) {
      setGrant({ ...grant, writers });
    }
  }
  const mode: RoomPermissionMode = grant ? "full_access" : "auto";

  return {
    mode,
    granted: grant !== null,
    /** The confirmation was dropped, which the screen says. */
    accessReset,
    confirm() {
      setGrant({ folder, writers: team?.map((row) => row.provider) ?? [] });
      setAccessReset(false);
    },
    clear: () => setGrant(null),
  };
}
