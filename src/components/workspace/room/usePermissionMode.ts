import { useMutation, useMutationState, useQueryClient } from "@tanstack/react-query";
import { hub, type RoomDetail } from "../../../lib/api";

type PermissionModeAction =
  | { kind: "set"; mode: "auto"; continueTurn: boolean }
  | { kind: "grant" }
  | { kind: "revoke" };

/** Saves the room permission mode or room-wide Full access grant, and applies it to a running turn. Pending and error state outlive the Room that started the save. */
export function usePermissionMode(code: string, roomKey: string[], reloadRoom: () => Promise<unknown>) {
  const client = useQueryClient();
  const mutationKey = ["room", code, "permission-mode"];
  const mutationFilter = { mutationKey, exact: true };
  const save = useMutation({
    mutationKey,
    mutationFn: (action: PermissionModeAction) => {
      if (action.kind === "grant") {
        return hub.setPermissionMode(code, "full_access", {
          confirmFullAccess: true,
        });
      }
      if (action.kind === "revoke") {
        return hub.clearFullAccess(code);
      }
      return hub.setPermissionMode(code, action.mode, { continueTurn: action.continueTurn });
    },
    retry: false,
    onSuccess: async (saved, action) => {
      await client.cancelQueries({ queryKey: roomKey, exact: true });
      client.setQueryData<RoomDetail>(roomKey, (current) => current && ({
        ...current,
        room: { ...current.room, permission_mode: saved.permission_mode },
        base_permission_mode: action.kind === "set" ? action.mode : current.base_permission_mode,
        full_access_session: action.kind === "grant",
      }));
      void reloadRoom();
    },
  });
  // Its own key: applying does not hold back a message, which joins the continued turn.
  const applyKey = [...mutationKey, "apply"];
  const applyFilter = { mutationKey: applyKey, exact: true };
  const apply = useMutation({
    mutationKey: applyKey,
    mutationFn: () => hub.applyPermissionMode(code),
    retry: false,
    // Also when nothing was restarted: the turn has ended, so its hint has to go.
    onSuccess: () => reloadRoom(),
  });
  const latestSave = useMutationState({ filters: mutationFilter }).at(-1);
  const latestApply = useMutationState({ filters: applyFilter }).at(-1);
  const isSaving = () => client.isMutating(mutationFilter) > 0;
  const applyFailed = latestApply?.status === "error";
  // A later mode change makes an earlier failure to apply obsolete.
  const applyErrorIsCurrent = applyFailed && latestApply.submittedAt >= (latestSave?.submittedAt ?? 0);

  function change(mode: "auto", continueTurn: boolean) {
    if (!isSaving()) save.mutate({ kind: "set", mode, continueTurn });
  }

  function applyNow() {
    if (!isSaving() && client.isMutating(applyFilter) === 0) apply.mutate();
  }

  function grantFullAccess() {
    if (!isSaving()) save.mutate({ kind: "grant" });
  }

  function revokeFullAccess() {
    if (!isSaving()) save.mutate({ kind: "revoke" });
  }

  return {
    change,
    grantFullAccess,
    revokeFullAccess,
    applyNow,
    applying: latestApply?.status === "pending",
    applyError: applyErrorIsCurrent ? String(latestApply.error) : null,
    isSaving,
    saving: latestSave?.status === "pending",
    error: latestSave?.status === "error" ? String(latestSave.error) : null,
  };
}
