import { useMemo } from "react";
import { useQuery } from "@tanstack/react-query";
import { hub, type RoomScope } from "../../../lib/api";
import { indexProviders, PROVIDERS } from "../../../lib/providers";
import { labelListOptions } from "../../../stores/libraryQueries";
import { providerCatalogOptions } from "../../../stores/providerCatalog";
import type { NewRoomDraft } from "./newRoomDraft";
import { connected, resolveRoomProviders } from "./roomProviders";

/** The team a new room would open with, from data read for this visit. Null until every read has answered. */
export function useRoomTeam(choice: NewRoomDraft["choice"], scope: RoomScope = "project") {
  // The team is read fresh for each visit, so it follows the last room and what is connected now.
  const defaultsQuery = useQuery({
    queryKey: ["roomDefaults", scope],
    queryFn: () => hub.roomDefaults(scope),
    retry: false,
    refetchOnMount: "always",
    refetchOnWindowFocus: false,
    refetchOnReconnect: false,
  });
  const catalogQuery = useQuery({ ...providerCatalogOptions, refetchOnMount: "always", select: indexProviders });
  const labelsQuery = useQuery({ ...labelListOptions, retry: false, refetchOnMount: "always" });
  const queries = [defaultsQuery, catalogQuery, labelsQuery];
  const ready = queries.every((query) => query.isSuccess && query.isFetchedAfterMount && !query.isFetching);
  const loadError = queries.find((query) => query.isError && !query.isFetching)?.error;

  const team = useMemo(
    () =>
      ready && defaultsQuery.data && catalogQuery.data && labelsQuery.data
        ? resolveRoomProviders(defaultsQuery.data, catalogQuery.data, labelsQuery.data, choice ?? undefined)
        : null,
    [ready, defaultsQuery.data, catalogQuery.data, labelsQuery.data, choice],
  );
  const noneConnected = team !== null && !PROVIDERS.some(({ id }) => connected(catalogQuery.data?.[id]));

  return {
    team,
    noneConnected,
    loadError,
    clis: catalogQuery.data,
    labels: labelsQuery.data,
    reload: () => queries.forEach((query) => void query.refetch()),
  };
}
