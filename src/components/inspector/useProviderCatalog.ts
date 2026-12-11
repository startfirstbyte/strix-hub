import { useQuery, useQueryClient } from "@tanstack/react-query";
import { useState } from "react";
import { indexProviders } from "../../lib/providers";
import { readProviderCache } from "../../stores/providerCache";
import { fetchProviderCatalog, providerCatalogOptions } from "../../stores/providerCatalog";

export function useProviderCatalog() {
  const client = useQueryClient();
  const [cachedSuggestions] = useState(readProviderCache);
  const query = useQuery({ ...providerCatalogOptions, select: indexProviders });

  async function refresh(force = false) {
    try {
      await fetchProviderCatalog(client, force);
    } catch {
      // The query exposes request errors to the dialog.
    }
  }

  return {
    clis: query.data ?? cachedSuggestions,
    refreshing: query.isFetching,
    error: !query.isFetching && query.isError ? String(query.error) : null,
    refresh,
  };
}
