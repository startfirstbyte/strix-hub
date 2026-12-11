import { useCallback, useEffect, useRef, useState } from "react";

interface PollRun<T> {
  load: () => Promise<T>;
  request: number;
  pending: boolean;
}

interface Snapshot<T> {
  load: () => Promise<T>;
  data: T | null;
  error: string | null;
}

/** Poll a stable loader. An explicit reload starts a fresh read and reports whether it was applied. */
export function usePoll<T>(load: () => Promise<T>, ms: number, enabled = true) {
  const active = useRef<PollRun<T> | null>(null);
  const [snapshot, setSnapshot] = useState<Snapshot<T> | null>(null);

  const reload = useCallback(async () => {
    const run = active.current;
    if (!run || run.load !== load) return false;
    const request = ++run.request;
    run.pending = true;
    const isCurrent = () => active.current === run && run.request === request;

    try {
      const data = await load();
      if (!isCurrent()) return false;
      setSnapshot({ load, data, error: null });
      return true;
    } catch (error) {
      if (isCurrent()) {
        setSnapshot((previous) => ({
          load,
          data: previous?.load === load ? previous.data : null,
          error: String(error),
        }));
      }
      return false;
    } finally {
      if (isCurrent()) run.pending = false;
    }
  }, [load]);

  useEffect(() => {
    if (!enabled) {
      setSnapshot(null);
      return;
    }
    const run: PollRun<T> = { load, request: 0, pending: false };
    active.current = run;
    void reload();
    const timer = window.setInterval(() => {
      if (!run.pending) void reload();
    }, ms);
    return () => {
      active.current = null;
      window.clearInterval(timer);
    };
  }, [enabled, load, ms, reload]);

  const current = enabled && snapshot?.load === load ? snapshot : null;
  return { data: current?.data ?? null, error: current?.error ?? null, reload };
}
