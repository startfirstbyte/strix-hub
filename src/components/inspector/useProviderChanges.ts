import { useEffect, useRef, useState } from "react";
import { hub } from "../../lib/api";

type Phase = "idle" | "writing" | "refreshing" | "refreshFailed";
type Write = () => Promise<unknown>;
type RoomSnapshot = Awaited<ReturnType<typeof hub.room>>;

/** Keep writes locked until the room has accepted a fresh snapshot. */
export function useProviderChanges(
  room: { reload: () => Promise<boolean>; getData: () => RoomSnapshot | null },
  reloadRelated: () => void,
) {
  const active = useRef(true);
  const queuedWrites = useRef<Write[]>([]);
  const currentPhase = useRef<Phase>("idle");
  const [phase, setPhase] = useState<Phase>("idle");
  const [writeError, setWriteError] = useState<string | null>(null);

  useEffect(() => {
    active.current = true;
    return () => {
      active.current = false;
      queuedWrites.current.length = 0;
    };
  }, []);

  function enter(next: Phase) {
    currentPhase.current = next;
    setPhase(next);
  }

  async function refresh() {
    enter("refreshing");
    const applied = await room.reload();
    if (!active.current) return;
    enter(applied ? "idle" : "refreshFailed");
    if (applied) reloadRelated();
  }

  async function drainWrites() {
    while (active.current && currentPhase.current === "idle") {
      const write = queuedWrites.current.shift();
      if (!write) return;
      enter("writing");
      try {
        await write();
      } catch (error) {
        if (!active.current) return;
        setWriteError(String(error));
        enter("idle");
        continue;
      }
      if (active.current) await refresh();
    }
  }

  function enqueue(write: Write) {
    if (!active.current) return;
    if (currentPhase.current === "idle") setWriteError(null);
    queuedWrites.current.push(write);
    void drainWrites();
  }

  function run(write: Write) {
    if (currentPhase.current !== "idle") return;
    enqueue(write);
  }

  function assignLabel(memberId: number, labelId: number) {
    enqueue(async () => {
      const member = room.getData()?.members.find((item) => item.id === memberId && item.status !== "removed");
      if (!member) throw new Error("The label was created, but its provider is no longer in this room.");
      const ids = member.labels.map((label) => label.id);
      if (!ids.includes(labelId)) await hub.updateMemberLabels(memberId, [...ids, labelId]);
    });
  }

  async function retry() {
    if (!active.current || currentPhase.current !== "refreshFailed") return;
    await refresh();
    await drainWrites();
  }

  return {
    busy: phase !== "idle",
    error: phase === "refreshFailed"
      ? "Changes were saved. Reload the room before making another change."
      : writeError,
    retry: phase === "refreshFailed" ? retry : null,
    run,
    assignLabel,
  };
}
