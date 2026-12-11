import { useCallback, useEffect, useRef, useState } from "react";
import { hub } from "../../lib/api";
import { indexProviders } from "../../lib/providers";
import { readProviderCache, writeProviderCache } from "./providerCache";

export function useProviderCatalog() {
  const [clis, setClis] = useState(readProviderCache);
  const [refreshing, setRefreshing] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const request = useRef(0);

  const refresh = useCallback(async (force = false) => {
    const sequence = ++request.current;
    setRefreshing(true);
    setError(null);
    try {
      const list = await hub.providers(force);
      if (sequence !== request.current) return;
      const next = indexProviders(list);
      setClis(next);
      writeProviderCache(next);
    } catch (error) {
      if (sequence === request.current) setError(String(error));
    } finally {
      if (sequence === request.current) setRefreshing(false);
    }
  }, []);

  useEffect(() => {
    void refresh();
    return () => { request.current += 1; };
  }, [refresh]);

  return { clis, refreshing, error, refresh };
}
