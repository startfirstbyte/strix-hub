import { useMutation, useMutationState, useQueryClient } from "@tanstack/react-query";
import { hub, type RoomDetail } from "../../../lib/api";

type PermissionModeAction =
  | { kind: "set"; mode: "plan" | "auto" }
  | { kind: "grant"; memberId: number }
  | { kind: "revoke" };

/** Saves the room permission mode or writer-session Full access grant. Pending and error state outlive the Room that started the save. */
export function usePermissionMode(code: string, roomKey: string[], reloadRoom: () => Promise<unknown>) {
  const client = useQueryClient();
  const mutationKey = ["room", code, "permission-mode"];
  const mutationFilter = { mutationKey, exact: true };
  const save = useMutation({
    mutationKey,
    mutationFn: (action: PermissionModeAction) => {
      if (action.kind === "grant") {
        return hub.setPermissionMode(code, "full_access", {
          memberId: action.memberId,
          confirmFullAccess: true,
        });
      }
      if (action.kind === "revoke") {
        return hub.clearFullAccess(code);
      }
      return hub.setPermissionMode(code, action.mode);
    },
    retry: false,
    onSuccess: async (saved, action) => {
      await client.cancelQueries({ queryKey: roomKey, exact: true });
      client.setQueryData<RoomDetail>(roomKey, (current) => current && ({
        ...current,
        room: { ...current.room, permission_mode: saved.permission_mode },
        base_permission_mode: action.kind === "set" ? action.mode : current.base_permission_mode,
        full_access_session: action.kind === "grant",
        full_access_member_id: action.kind === "grant" ? action.memberId : null,
      }));
      void reloadRoom();
    },
  });
  const latestSave = useMutationState({ filters: mutationFilter }).at(-1);
  const isSaving = () => client.isMutating(mutationFilter) > 0;

  function change(mode: "plan" | "auto") {
    if (!isSaving()) save.mutate({ kind: "set", mode });
  }

  function grantFullAccess(memberId: number) {
    if (!isSaving()) save.mutate({ kind: "grant", memberId });
  }

  function revokeFullAccess() {
    if (!isSaving()) save.mutate({ kind: "revoke" });
  }

  return {
    change,
    grantFullAccess,
    revokeFullAccess,
    isSaving,
    saving: latestSave?.status === "pending",
    error: latestSave?.status === "error" ? String(latestSave.error) : null,
  };
}
