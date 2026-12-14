import { useMutation, useMutationState, useQueryClient } from "@tanstack/react-query";
import { hub, type RoomDetail, type RoomPermissionMode } from "../../../lib/api";

/** Saves the room permission mode. The pending and error state outlive the Room that started the save. */
export function usePermissionMode(code: string, roomKey: string[], reloadRoom: () => Promise<unknown>) {
  const client = useQueryClient();
  const mutationKey = ["room", code, "permission-mode"];
  const mutationFilter = { mutationKey, exact: true };
  const save = useMutation({
    mutationKey,
    mutationFn: (mode: RoomPermissionMode) => hub.setPermissionMode(code, mode),
    retry: false,
    onSuccess: async (saved) => {
      await client.cancelQueries({ queryKey: roomKey, exact: true });
      client.setQueryData<RoomDetail>(roomKey, (current) => current && ({
        ...current,
        room: { ...current.room, permission_mode: saved.permission_mode },
      }));
      void reloadRoom();
    },
  });
  const latestSave = useMutationState({ filters: mutationFilter }).at(-1);
  const isSaving = () => client.isMutating(mutationFilter) > 0;

  function change(mode: RoomPermissionMode) {
    if (!isSaving()) save.mutate(mode);
  }

  return {
    change,
    isSaving,
    saving: latestSave?.status === "pending",
    error: latestSave?.status === "error" ? String(latestSave.error) : null,
  };
}
