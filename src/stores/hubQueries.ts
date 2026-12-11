import { useQuery, useQueryClient, type Query, type QueryFunctionContext, type QueryKey } from "@tanstack/react-query";
import { useEffect, useRef } from "react";

const latestReads = new WeakMap<Query, Promise<boolean>>();

/** Poll a Hub resource and allow writes to await a fresh read for the same key. */
export function useHubQuery<T>(queryKey: QueryKey, load: () => Promise<T>, interval: number, enabled = true) {
  const client = useQueryClient();
  const options = {
    queryKey,
    queryFn: ({ signal }: QueryFunctionContext) => {
      signal.throwIfAborted();
      return load();
    },
    retry: false,
  };
  const result = useQuery({ ...options, enabled, refetchInterval: interval, refetchIntervalInBackground: true });
  const query = client.getQueryCache().find({ queryKey, exact: true });
  const active = useRef<Query | undefined>(undefined);
  useEffect(() => {
    active.current = enabled ? query : undefined;
    return () => { active.current = undefined; };
  }, [query, enabled]);

  const isCurrent = () => query !== undefined && active.current === query;

  async function reload() {
    if (!isCurrent() || !query) return false;
    // Cancellation takes effect immediately even if the Tauri call is still in flight.
    // A post-write read must start after the write, including on an empty cache.
    void client.cancelQueries({ queryKey, exact: true });
    let read = client.fetchQuery({ ...options, staleTime: 0 }).then(() => true, () => false);
    latestReads.set(query, read);
    while (isCurrent()) {
      const applied = await read;
      const latest = latestReads.get(query);
      if (!latest || latest === read) return isCurrent() && applied;
      // A newer reload can cancel our read while other writes are waiting on it.
      read = latest;
    }
    return false;
  }

  return {
    data: enabled ? result.data ?? null : null,
    error: enabled && result.error != null ? String(result.error) : null,
    getData: () => isCurrent() ? client.getQueryData<T>(queryKey) ?? null : null,
    reload,
  };
}
