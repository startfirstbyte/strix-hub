import { useRef, useState } from "react";

type Phase = "idle" | "writing" | "refreshing" | "refreshFailed";

/** Keep writes locked until the room has accepted a fresh snapshot. */
export function useProviderChanges(reloadRoom: () => Promise<boolean>, reloadRelated: () => void) {
  const currentPhase = useRef<Phase>("idle");
  const [phase, setPhase] = useState<Phase>("idle");
  const [error, setError] = useState<string | null>(null);

  function enter(next: Phase) {
    currentPhase.current = next;
    setPhase(next);
  }

  async function refresh() {
    enter("refreshing");
    if (await reloadRoom()) {
      setError(null);
      enter("idle");
      reloadRelated();
    } else {
      setError("Changes were saved. Reload the room before making another change.");
      enter("refreshFailed");
    }
  }

  async function run(write: () => Promise<unknown>) {
    if (currentPhase.current !== "idle") return;
    enter("writing");
    setError(null);
    try {
      await write();
    } catch (error) {
      setError(String(error));
      enter("idle");
      return;
    }
    await refresh();
  }

  return {
    busy: phase !== "idle",
    error,
    retry: phase === "refreshFailed" ? () => {
      if (currentPhase.current === "refreshFailed") void refresh();
    } : null,
    run,
  };
}
