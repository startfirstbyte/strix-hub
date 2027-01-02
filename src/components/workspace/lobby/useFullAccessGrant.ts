import { useState } from "react";
import type { NewRoomProvider, Provider, RoomPermissionMode } from "../../../lib/api";

export type FullAccessTarget =
  | { readonly kind: "general" }
  | { readonly kind: "folder"; readonly path: string | null };

function targetKey(target: FullAccessTarget): string {
  switch (target.kind) {
    case "general":
      return "general";
    case "folder":
      return `folder:${target.path ?? ""}`;
    default: {
      const unknown: never = target;
      return unknown;
    }
  }
}

/** The Full access confirmation of the New room screen, which holds for one target and the writers it named. */
export function useFullAccessGrant(target: FullAccessTarget, team: NewRoomProvider[] | null) {
  // Full access is confirmed for one target (folder or General) and named writers. Null means Auto.
  const [grant, setGrant] = useState<{ targetKey: string; writers: Provider[] } | null>(null);
  const [accessReset, setAccessReset] = useState(false);
  const key = targetKey(target);

  // A new target or a new writer was not part of the confirmation, so it goes back to Auto.
  if (grant) {
    const writers = team?.map((row) => row.provider);
    if (grant.targetKey !== key || writers?.some((id) => !grant.writers.includes(id))) {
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
      setGrant({ targetKey: key, writers: team?.map((row) => row.provider) ?? [] });
      setAccessReset(false);
    },
    clear: () => setGrant(null),
  };
}
