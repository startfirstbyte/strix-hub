import { queryOptions, useQueries, useQueryClient } from "@tanstack/react-query";
import { hub, type Provider } from "../lib/api";
import { PROVIDERS } from "../lib/providers";

/** The Hub caches each read, so these only bound how old the header's warning can be. */
const STALE_MS = 5 * 60_000;
const POLL_MS = 10 * 60_000;

const usageOptions = (provider: Provider) =>
  queryOptions({
    queryKey: ["provider-usage", provider],
    queryFn: () => hub.providerUsage(provider),
    staleTime: STALE_MS,
    // `agy` can flash a window on Windows, so it is read on open and on Refresh, never in the background.
    refetchInterval: provider === "antigravity" ? false : POLL_MS,
    retry: false,
    refetchOnWindowFocus: false,
    refetchOnReconnect: false,
  });

/** Account limits of every provider. Each one loads on its own, so a slow CLI does not hold the others. */
export function useProviderUsage() {
  const client = useQueryClient();
  const queries = useQueries({ queries: PROVIDERS.map((meta) => usageOptions(meta.id)) });

  function refresh() {
    for (const { id } of PROVIDERS) {
      const options = usageOptions(id);
      // An explicit refresh must supersede a pending cached read.
      void client.cancelQueries({ queryKey: options.queryKey, exact: true });
      // A failure stays on the query, where the popover reads it.
      void client.prefetchQuery({ ...options, queryFn: () => hub.providerUsage(id, true), staleTime: 0 });
    }
  }

  return {
    entries: PROVIDERS.map((meta, index) => ({
      meta,
      usage: queries[index].data,
      error: queries[index].error,
    })),
    fetching: queries.some((query) => query.isFetching),
    refresh,
  };
}
