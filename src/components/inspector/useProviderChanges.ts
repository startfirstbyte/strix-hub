import { skipToken, useQuery, useQueryClient } from "@tanstack/react-query";
import { useEffect, useRef } from "react";
import { hub } from "../../lib/api";

type Phase = "idle" | "writing" | "refreshing" | "refreshFailed";
type Write = () => Promise<unknown>;
type RoomSnapshot = Awaited<ReturnType<typeof hub.room>>;
type ChangeState = { phase: Phase; writeError: string | null };
const IDLE: ChangeState = { phase: "idle", writeError: null };

/** Keep writes locked until the room has accepted a fresh snapshot. */
export function useProviderChanges(
  code: string,
  room: { reloadInBackground: () => Promise<boolean>; getData: () => RoomSnapshot | null },
  reloadRelated: () => void,
) {
  const client = useQueryClient();
  const queryKey = ["room", code, "providerChanges"];
  const { data: state = IDLE } = useQuery<ChangeState>({ queryKey, queryFn: skipToken });
  const getState = () => client.getQueryData<ChangeState>(queryKey) ?? IDLE;
  const active = useRef(true);
  const queuedWrites = useRef<Write[]>([]);

  useEffect(() => {
    active.current = true;
    const queue = queuedWrites.current;
    return () => {
      active.current = false;
      queue.length = 0;
    };
  }, []);

  function enter(phase: Phase, writeError = getState().writeError) {
    client.setQueryData<ChangeState>(queryKey, { phase, writeError });
  }

  async function refresh() {
    enter("refreshing");
    const applied = await room.reloadInBackground();
    enter(applied ? "idle" : "refreshFailed");
    if (applied && active.current) reloadRelated();
  }

  async function drainWrites() {
    while (active.current && getState().phase === "idle") {
      const write = queuedWrites.current.shift();
      if (!write) return;
      enter("writing");
      try {
        await write();
      } catch (error) {
        enter("idle", String(error));
        continue;
      }
      await refresh();
    }
  }

  function enqueue(write: Write) {
    if (!active.current) return;
    const state = getState();
    if (state.phase === "idle" && state.writeError) enter("idle", null);
    queuedWrites.current.push(write);
    void drainWrites();
  }

  function run(write: Write) {
    if (getState().phase !== "idle") return;
    enqueue(write);
  }

  function getLabelIds(memberId: number, missingMessage = "The provider is no longer in this room.") {
    const member = room.getData()?.members.find((item) => item.id === memberId && item.status !== "removed");
    if (!member) throw new Error(missingMessage);
    return member.labels.map((label) => label.id);
  }

  function toggleLabel(memberId: number, labelId: number) {
    run(() => {
      const ids = getLabelIds(memberId);
      const next = ids.includes(labelId) ? ids.filter((id) => id !== labelId) : [...ids, labelId];
      return hub.updateMemberLabels(memberId, next);
    });
  }

  function updateModel(memberId: number, model: string | null, effort: string | null) {
    run(() => hub.updateMemberLabels(memberId, getLabelIds(memberId), model, effort));
  }

  function assignLabel(memberId: number, labelId: number) {
    enqueue(async () => {
      const ids = getLabelIds(memberId, "The label was created, but its provider is no longer in this room.");
      if (!ids.includes(labelId)) await hub.updateMemberLabels(memberId, [...ids, labelId]);
    });
  }

  async function retry() {
    if (!active.current || getState().phase !== "refreshFailed") return;
    await refresh();
    await drainWrites();
  }

  return {
    busy: state.phase !== "idle",
    error: state.phase === "refreshFailed"
      ? "Changes were saved. Reload the room before making another change."
      : state.writeError,
    retry: state.phase === "refreshFailed" ? retry : null,
    run,
    toggleLabel,
    updateModel,
    assignLabel,
  };
}
