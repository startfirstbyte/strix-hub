import { useQuery, useQueryClient, type Query, type QueryFunctionContext, type QueryKey } from "@tanstack/react-query";
import { useEffect, useRef, useState, useSyncExternalStore } from "react";

const latestReads = new WeakMap<Query, Promise<boolean>>();

/** Polling interval for critical room feeds (messages, permissions, tasks) while the window is hidden. */
export const HIDDEN_CRITICAL_POLL_MS = 15_000;

export type HiddenPolling = "pause" | number;

export interface HubQueryOptions {
  enabled?: boolean;
  hidden?: HiddenPolling;
}

function currentDocument(): Document | undefined {
  if (typeof window !== "undefined" && window.document) return window.document;
  return typeof document !== "undefined" ? document : undefined;
}

function isDocumentHidden(): boolean {
  return currentDocument()?.visibilityState === "hidden";
}

function subscribeVisibility(onStoreChange: () => void): () => void {
  const doc = currentDocument();
  if (!doc) return () => {};
  doc.addEventListener("visibilitychange", onStoreChange);
  return () => doc.removeEventListener("visibilitychange", onStoreChange);
}

/**
 * Compute the active polling interval for `document.visibilityState` and refresh the query as soon
 * as the window becomes visible again. A visible but unfocused window keeps its normal interval.
 */
export function useVisibilityPolling(
  queryKey: QueryKey,
  interval: number,
  options: HubQueryOptions = {},
): number | false {
  const { enabled = true, hidden: hiddenBehavior = "pause" } = options;
  const client = useQueryClient();
  const hidden = useSyncExternalStore(subscribeVisibility, isDocumentHidden, () => false);
  const key = JSON.stringify(queryKey);

  useEffect(() => {
    const doc = currentDocument();
    if (!doc) return;
    let wasHidden = doc.visibilityState === "hidden";
    const onVisibilityChange = () => {
      const nextHidden = doc.visibilityState === "hidden";
      if (wasHidden && !nextHidden && enabled) {
        void client.refetchQueries(
          { queryKey: JSON.parse(key) as QueryKey, exact: true, type: "active" },
          { cancelRefetch: false },
        );
      }
      wasHidden = nextHidden;
    };
    doc.addEventListener("visibilitychange", onVisibilityChange);
    return () => doc.removeEventListener("visibilitychange", onVisibilityChange);
  }, [client, enabled, key]);

  if (!hidden) return interval;
  return hiddenBehavior === "pause" ? false : hiddenBehavior;
}

/**
 * A retry of a query with no data clears its `error`; keep the message until a read succeeds
 * so a failing resource does not flicker between error and loading on every poll.
 */
export function useStickyError(queryKey: QueryKey, error: unknown, hasData: boolean): string | null {
  const key = JSON.stringify(queryKey);
  const [last, setLast] = useState<{ key: string; message: string } | null>(null);
  const kept = last?.key === key ? last.message : null;
  const messageWithoutError = hasData ? null : kept;
  const message = error == null ? messageWithoutError : String(error);
  if (message !== kept) setLast(message === null ? null : { key, message });
  return message;
}

/** Poll a Hub resource and allow writes to await a fresh read for the same key. */
export function useHubQuery<T>(
  queryKey: QueryKey,
  load: () => Promise<T>,
  interval: number,
  hubOptions: HubQueryOptions = {},
) {
  const { enabled = true, hidden = "pause" } = hubOptions;
  const client = useQueryClient();
  const options = {
    queryKey,
    queryFn: ({ signal }: QueryFunctionContext) => {
      signal.throwIfAborted();
      return load();
    },
    retry: false,
  };
  const refetchInterval = useVisibilityPolling(queryKey, interval, { enabled, hidden });
  // Hidden behavior is controlled by `refetchInterval`, so visible-unfocused and critical hidden polls still run.
  const result = useQuery({ ...options, enabled, refetchInterval, refetchIntervalInBackground: true });
  const query = client.getQueryCache().find({ queryKey, exact: true });
  const active = useRef<Query | undefined>(undefined);
  useEffect(() => {
    active.current = enabled ? query : undefined;
    return () => { active.current = undefined; };
  }, [query, enabled]);

  const error = useStickyError(queryKey, enabled ? result.error : null, !enabled || result.data !== undefined);

  const isCurrent = () => query !== undefined && active.current === query;

  async function reloadSnapshot(inBackground: boolean) {
    if (!query || (!inBackground && !isCurrent())) return false;
    // Cancellation takes effect immediately even if the Tauri call is still in flight.
    // A post-write read must start after the write, including on an empty cache.
    void client.cancelQueries({ queryKey, exact: true });
    let read = client.fetchQuery({
      ...options,
      // A provider write still needs a fresh snapshot after its room view unmounts.
      queryFn: inBackground ? load : options.queryFn,
      staleTime: 0,
    }).then(() => true, () => false);
    latestReads.set(query, read);
    while (inBackground || isCurrent()) {
      const applied = await read;
      const latest = latestReads.get(query);
      if (!latest || latest === read) return (inBackground || isCurrent()) && applied;
      // A newer reload can cancel our read while other writes are waiting on it.
      read = latest;
    }
    return false;
  }

  return {
    data: enabled ? result.data ?? null : null,
    error,
    getData: () => isCurrent() ? client.getQueryData<T>(queryKey) ?? null : null,
    reload: () => reloadSnapshot(false),
    reloadInBackground: () => reloadSnapshot(true),
  };
}
