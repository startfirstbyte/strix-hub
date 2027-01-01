import { useEffect, useRef, useState } from "react";

/** Runs the editor's Hub writes one at a time, keeps their error, and knows whether the editor is still open. */
export function useWriteAction() {
  const [actionError, setActionError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const writingRef = useRef(false);
  const aliveRef = useRef(true);

  useEffect(() => {
    aliveRef.current = true;
    return () => {
      aliveRef.current = false;
    };
  }, []);

  async function runAction(work: () => Promise<void>) {
    if (writingRef.current) return;
    writingRef.current = true;
    setBusy(true);
    setActionError(null);
    try {
      await work();
    } catch (error) {
      if (aliveRef.current) setActionError(String(error));
    } finally {
      writingRef.current = false;
      if (aliveRef.current) setBusy(false);
    }
  }

  return { busy, actionError, setActionError, aliveRef, runAction };
}
