import { useEffect, useRef, useState } from "react";

/**
 * One write at a time for the control group that owns it. `run` ignores a second call while the
 * first is running, keeps the failure until it is dismissed, and resolves to whether it worked.
 */
export function useMcpAction() {
  const [pending, setPending] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const running = useRef(false);
  const trigger = useRef<HTMLElement | null>(null);

  useEffect(() => {
    if (pending) return;
    const element = trigger.current;
    trigger.current = null;
    // Disabling the control that started the write drops keyboard focus; give it back.
    const lost = !document.activeElement || document.activeElement === document.body;
    if (lost && element?.isConnected) element.focus();
  }, [pending]);

  async function run(failure: string, work: () => Promise<unknown>): Promise<boolean> {
    if (running.current) return false;
    running.current = true;
    const active = document.activeElement as HTMLElement | null;
    if (active && active !== document.body) trigger.current = active;
    setPending(true);
    setError(null);
    try {
      await work();
      return true;
    } catch (reason) {
      setError(`${failure}: ${String(reason)}`);
      return false;
    } finally {
      running.current = false;
      setPending(false);
    }
  }

  return { pending, error, run, dismiss: () => setError(null) };
}
