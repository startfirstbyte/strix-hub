import { useState } from "react";
import type { TaskAction } from "../../../lib/api";

/** Sends one action for a task, and keeps whether it is pending and why it failed. */
export function useTaskAction(taskId: number, onAction: (taskId: number, action: TaskAction) => Promise<void>) {
  const [busy, setBusy] = useState(false);
  const [actionError, setActionError] = useState<string | null>(null);

  async function run(action: TaskAction) {
    setBusy(true);
    setActionError(null);
    try {
      await onAction(taskId, action);
    } catch (e) {
      setActionError(String(e));
    } finally {
      setBusy(false);
    }
  }

  return { busy, actionError, run };
}
