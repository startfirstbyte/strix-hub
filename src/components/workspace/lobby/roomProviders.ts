import type { CliInfo, Label, NewRoomProvider, Provider, RoomDefaults } from "../../../lib/api";
import { PROVIDERS } from "../../../lib/providers.ts";
import { resolveAgentModel } from "../../inspector/agentModel.ts";

/** Installed and not known to be signed out; an unreadable sign-in status counts as connected. */
function connected(cli: CliInfo | undefined): boolean {
  return Boolean(cli?.path) && cli?.logged_in !== false;
}

/**
 * The providers a new room opens with: the last room's team, limited to what is connected now.
 * With no usable team, every connected provider joins. The Master always keeps a Code label,
 * so someone can edit files. Empty when nothing is connected.
 */
export function resolveRoomProviders(
  defaults: RoomDefaults,
  clis: Record<Provider, CliInfo | undefined>,
  labels: readonly Label[],
): NewRoomProvider[] {
  const saved = new Map(defaults.providers.map((p) => [p.provider, p]));
  const ready = PROVIDERS.map(({ id }) => id).filter((id) => connected(clis[id]));
  const team = ready.filter((id) => saved.get(id)?.enabled);
  const members = team.length > 0 ? team : ready;
  if (members.length === 0) return [];

  const master = members.find((id) => saved.get(id)?.master) ?? members[0];
  const allIds = labels.map((label) => label.id);
  const codeIds = new Set(labels.filter((label) => label.writes_code).map((label) => label.id));
  const rows = members.map((id) => {
    const def = saved.get(id);
    const fromSaved = def?.model || def?.effort ? { model: def.model ?? null, effort: def.effort ?? null } : null;
    const { model, effort } = resolveAgentModel(id, clis[id]?.models, fromSaved);
    return { provider: id, master: id === master, label_ids: [...(def?.label_ids ?? [])], model, effort };
  });
  if (!rows.some((row) => row.label_ids.some((id) => codeIds.has(id)))) {
    const lead = rows.find((row) => row.master)!;
    lead.label_ids = allIds;
  }
  return rows;
}
