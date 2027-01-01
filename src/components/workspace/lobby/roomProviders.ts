import type { CliInfo, Label, NewRoomProvider, Provider, RoomDefaultProvider, RoomDefaults } from "../../../lib/api";
import { PROVIDERS } from "../../../lib/providers.ts";
import { resolveAgentModel, type AgentModel } from "../../inspector/agentModel.ts";

/** Installed and not known to be signed out; an unreadable sign-in status counts as connected. */
export function connected(cli: CliInfo | undefined): boolean {
  return Boolean(cli?.path) && cli?.logged_in !== false;
}

/** The model and effort saved from the last room; null when neither was saved. */
function savedModel(def: RoomDefaultProvider | undefined): AgentModel | null {
  return def?.model || def?.effort ? { model: def.model ?? null, effort: def.effort ?? null } : null;
}

/**
 * The providers a new room opens with: the last room's team, limited to what is connected now.
 * With no usable team, every connected provider joins: the Master takes every label and the rest
 * take the labels that do not edit code. The Master always keeps a Code label, so someone can
 * edit files. Empty when nothing is connected.
 * With a `choice`, the members are the connected providers the user ticked instead; a chosen
 * provider without saved labels gets the labels that do not edit code.
 */
export function resolveRoomProviders(
  defaults: RoomDefaults,
  clis: Record<Provider, CliInfo | undefined>,
  labels: readonly Label[],
  choice?: { providers: Provider[]; master: Provider | null },
): NewRoomProvider[] {
  const saved = new Map(defaults.providers.map((p) => [p.provider, p]));
  const ready = PROVIDERS.map(({ id }) => id).filter((id) => connected(clis[id]));
  const team = ready.filter((id) => saved.get(id)?.enabled);
  const unchosen = team.length > 0 ? team : ready;
  const members = choice ? ready.filter((id) => choice.providers.includes(id)) : unchosen;
  if (members.length === 0) return [];

  const chosen = members.find((id) => id === choice?.master);
  const master = chosen ?? members.find((id) => saved.get(id)?.master) ?? members[0];
  const allIds = labels.map((label) => label.id);
  const known = new Set(allIds);
  const codeIds = new Set(labels.filter((label) => label.writes_code).map((label) => label.id));
  const readOnlyIds = labels.filter((l) => !l.writes_code).map((l) => l.id);
  const fallback = !choice && team.length === 0;
  const rows = members.map((id) => {
    const def = saved.get(id);
    const { model, effort } = resolveAgentModel(id, clis[id]?.models, savedModel(def));
    // Labels deleted since the last room are dropped.
    let label_ids = (def?.label_ids ?? []).filter((labelId) => known.has(labelId));
    if (fallback) label_ids = id === master ? allIds : readOnlyIds;
    else if (choice && label_ids.length === 0) label_ids = id === master && members.length === 1 ? allIds : readOnlyIds;
    return { provider: id, master: id === master, label_ids, model, effort };
  });
  if (!rows.some((row) => row.label_ids.some((id) => codeIds.has(id)))) {
    const lead = rows.find((row) => row.master)!;
    lead.label_ids = [...new Set([...lead.label_ids, ...codeIds])];
  }
  return rows;
}
