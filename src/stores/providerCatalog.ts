import { queryOptions, type QueryClient } from "@tanstack/react-query";
import { hub, type CliInfo } from "../lib/api";
import { indexProviders } from "../lib/providers";
import { writeProviderCache } from "./providerCache";

async function loadProviderCatalog(signal: AbortSignal, force = false) {
  const providers = await hub.providers(force);
  // The Tauri request can finish after React Query has superseded it.
  signal.throwIfAborted();
  writeProviderCache(indexProviders(providers));
  return providers;
}

export const providerCatalogOptions = queryOptions({
  queryKey: ["providers"],
  queryFn: ({ signal }) => loadProviderCatalog(signal),
  staleTime: 0,
  retry: false,
  refetchOnWindowFocus: false,
  refetchOnReconnect: false,
});

export function fetchProviderCatalog(client: QueryClient, force = false) {
  if (!force) return client.fetchQuery(providerCatalogOptions);
  // An explicit probe must supersede a pending cached read.
  void client.cancelQueries({ queryKey: providerCatalogOptions.queryKey, exact: true });
  return client.fetchQuery({
    ...providerCatalogOptions,
    queryFn: ({ signal }) => loadProviderCatalog(signal, true),
  });
}

export function rememberProvider(client: QueryClient, entry: CliInfo) {
  const previous = client.getQueryData(providerCatalogOptions.queryKey);
  if (!previous) return;
  // A list read started before this probe could carry the old login status.
  void client.cancelQueries({ queryKey: providerCatalogOptions.queryKey, exact: true });
  const providers = previous.map((provider) => provider.provider === entry.provider ? entry : provider);
  client.setQueryData(providerCatalogOptions.queryKey, providers);
  writeProviderCache(indexProviders(providers));
}
