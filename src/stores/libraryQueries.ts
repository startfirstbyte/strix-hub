import { queryOptions, type QueryClient } from "@tanstack/react-query";
import { hub, type Label } from "../lib/api";

export const roleListOptions = queryOptions({ queryKey: ["roles"] as const, queryFn: () => hub.roles() });
export const roleLibraryOptions = queryOptions({ queryKey: ["roleLibrary"] as const, queryFn: () => hub.roleLibrary() });
export const labelListOptions = queryOptions({ queryKey: ["labels"] as const, queryFn: () => hub.labels() });
export const skillListOptions = (archived: boolean) =>
  queryOptions({ queryKey: ["skills", archived] as const, queryFn: () => hub.skills(archived) });
export const skillOptions = (id: number) =>
  queryOptions({ queryKey: ["skill", id] as const, queryFn: () => hub.skill(id) });
export const skillRevisionOptions = (id: number, revision: number) =>
  queryOptions({
    queryKey: ["skillRevision", id, revision] as const,
    queryFn: () => hub.skillRevision(id, revision),
  });

export function rememberLabel(client: QueryClient, label: Label) {
  const { queryKey } = labelListOptions;
  void client.cancelQueries({ queryKey, exact: true });
  client.setQueryData(queryKey, (labels = []) =>
    labels.some((item) => item.id === label.id) ? labels : [...labels, label],
  );
  void client.invalidateQueries({ queryKey, exact: true });
}
