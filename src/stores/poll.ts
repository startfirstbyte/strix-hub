import { useCallback, useEffect, useRef, useState } from "react";

interface PollRun<T> {
  load: () => Promise<T>;
  request: number;
  data: T | null;
  waiters: Array<(applied: boolean) => void>;
}

interface Snapshot<T> {
  load: () => Promise<T>;
  data: T | null;
  error: string | null;
}

/** Poll a stable loader. A reload waits for its read or a newer read to settle. */
export function usePoll<T>(load: () => Promise<T>, ms: number, enabled = true) {
  const active = useRef<PollRun<T> | null>(null);
  const [snapshot, setSnapshot] = useState<Snapshot<T> | null>(null);

  // A queued write can read the accepted data before React renders the snapshot.
  const getData = useCallback(() => {
    const run = active.current;
    return run?.load === load ? run.data : null;
  }, [load]);

  const reload = useCallback(() => {
    const run = active.current;
    if (!run || run.load !== load) return Promise.resolve(false);
    const request = ++run.request;
    const isCurrent = () => active.current === run && run.request === request;
    const result = new Promise<boolean>((resolve) => { run.waiters.push(resolve); });

    void (async () => {
      let applied = false;
      try {
        const data = await load();
        if (!isCurrent()) return;
        run.data = data;
        setSnapshot({ load, data, error: null });
        applied = true;
      } catch (error) {
        if (isCurrent()) setSnapshot({ load, data: run.data, error: String(error) });
      } finally {
        // A newer read settles the callers of any reads it superseded.
        if (isCurrent()) run.waiters.splice(0).forEach((resolve) => resolve(applied));
      }
    })();

    return result;
  }, [load]);

  useEffect(() => {
    if (!enabled) {
      setSnapshot(null);
      return;
    }
    const run: PollRun<T> = { load, request: 0, data: null, waiters: [] };
    active.current = run;
    void reload();
    const timer = window.setInterval(() => {
      if (run.waiters.length === 0) void reload();
    }, ms);
    return () => {
      active.current = null;
      window.clearInterval(timer);
      run.waiters.splice(0).forEach((resolve) => resolve(false));
    };
  }, [enabled, load, ms, reload]);

  const current = enabled && snapshot?.load === load ? snapshot : null;
  return { data: current?.data ?? null, error: current?.error ?? null, getData, reload };
}
