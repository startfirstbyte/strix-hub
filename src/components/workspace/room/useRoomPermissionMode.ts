import { useMemo } from "react";
import type { Member } from "../../../lib/api";
import { usePermissionMode } from "./usePermissionMode";
import type { useRoomData } from "./useRoomData";

/** What the chat needs to show and change the room's permission mode. Undefined until the room is read. */
export function useRoomPermissionMode(
  code: string,
  { roomKey, room, activeAgents }: {
    roomKey: string[];
    room: ReturnType<typeof useRoomData>["room"];
    activeAgents: Member[];
  },
) {
  const permissionMode = usePermissionMode(code, roomKey, room.reloadInBackground);

  const selectedMode = room.data?.room?.permission_mode ?? null;
  const fullAccessEligibleIds = useMemo(
    () => new Set(room.data?.full_access_eligible_member_ids ?? []),
    [room.data?.full_access_eligible_member_ids],
  );
  const fullAccessWriters = useMemo(
    () => activeAgents.filter((member) => fullAccessEligibleIds.has(member.id)),
    [activeAgents, fullAccessEligibleIds],
  );

  if (!room.data?.room) return undefined;
  const detail = room.data;
  const outdatedMember = activeAgents.find((member) => member.id === detail.outdated_mode_member_id);
  return {
    value: selectedMode,
    fullAccessSession: detail.full_access_session,
    fullAccessTurn: detail.full_access_turn,
    fullAccessWriters,
    saving: permissionMode.saving,
    working: activeAgents.some((member) => member.status === "working"),
    error: permissionMode.error,
    onSelect: (mode: "auto") => permissionMode.change(mode, Boolean(detail.full_access_session)),
    onGrantFullAccess: permissionMode.grantFullAccess,
    onRevokeFullAccess: permissionMode.revokeFullAccess,
    isSaving: permissionMode.isSaving,
    outdatedTurn: outdatedMember && {
      label: outdatedMember.label,
      mode: detail.outdated_mode ?? null,
      applying: permissionMode.applying,
      error: permissionMode.applyError,
      onApply: permissionMode.applyNow,
    },
  };
}
