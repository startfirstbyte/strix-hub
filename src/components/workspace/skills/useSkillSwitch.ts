import { useRef, useState } from "react";
import { useQueryClient } from "@tanstack/react-query";
import { hub, type SkillSummary } from "../../../lib/api";
import { cacheSwitchedSkill } from "./skillCache";

/** The on/off switches of the list and the editor: one request at a time, and its error. */
export function useSkillSwitch(onSwitched: (message: string) => void) {
  const client = useQueryClient();
  const [togglingId, setTogglingId] = useState<number | null>(null);
  const [error, setError] = useState<string | null>(null);
  const togglingRef = useRef(false);

  /** Saves the switch at once. It never touches the open editor's draft or the selection. */
  async function setSkillEnabled(skill: Pick<SkillSummary, "id" | "name">, enabled: boolean) {
    if (togglingRef.current) return;
    togglingRef.current = true;
    setTogglingId(skill.id);
    setError(null);
    try {
      cacheSwitchedSkill(client, await hub.setSkillEnabled(skill.id, enabled));
      onSwitched(
        enabled
          ? `${skill.name} is on. Agents can choose it from their next turn.`
          : `${skill.name} is off. Agents will not use it from their next turn.`,
      );
    } catch (reason) {
      setError(String(reason));
    } finally {
      togglingRef.current = false;
      setTogglingId(null);
    }
  }

  return { togglingId, error, dismissError: () => setError(null), setSkillEnabled };
}
