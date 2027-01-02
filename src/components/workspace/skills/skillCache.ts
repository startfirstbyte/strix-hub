import type { QueryClient } from "@tanstack/react-query";
import type { SkillDetail, SkillSummary } from "../../../lib/api";
import { skillListOptions, skillOptions, skillScriptTrustsOptions } from "../../../stores/libraryQueries";

function summaryOf(saved: SkillDetail): SkillSummary {
  return {
    id: saved.id,
    name: saved.name,
    description: saved.description,
    enabled: saved.enabled,
    revision: saved.revision,
    revision_id: saved.revision_id,
    archived: saved.archived,
    updated_at: saved.updated_at,
    proposed_by: saved.proposed_by,
    document_count: saved.document_count ?? saved.documents?.length ?? 0,
    script_count: saved.script_count ?? saved.scripts?.length ?? 0,
  };
}

/** Puts a saved revision in the detail cache and at the top of its list, then reads both again. */
export function cacheSavedSkill(client: QueryClient, saved: SkillDetail) {
  const summary = summaryOf(saved);
  client.setQueryData(skillOptions(saved.id).queryKey, saved);
  client.setQueryData(skillListOptions(saved.archived).queryKey, (existing = []) => [
    summary,
    ...existing.filter((item) => item.id !== saved.id),
  ]);
  client.setQueryData(skillListOptions(!saved.archived).queryKey, (existing) =>
    existing?.filter((item) => item.id !== saved.id),
  );
  void client.invalidateQueries({ queryKey: ["skills"] });
  // A new revision can change or drop a script, which ends its trust.
  void client.invalidateQueries({ queryKey: skillScriptTrustsOptions(saved.id).queryKey });
}

/**
 * Archive and restore change no content, so only the state is copied. A summary's revision on top
 * of cached scripts would let a Save drop a newer script instead of reporting a conflict.
 */
function cacheDetailState(client: QueryClient, { id, archived, enabled, updated_at }: SkillSummary) {
  client.setQueryData(skillOptions(id).queryKey, (prev) =>
    prev ? { ...prev, archived, enabled, updated_at } : prev,
  );
}

/** Takes an archived or restored skill out of the list it left. */
export function cacheMovedSkill(client: QueryClient, summary: SkillSummary, leftArchived: boolean) {
  cacheDetailState(client, summary);
  client.setQueryData(skillListOptions(leftArchived).queryKey, (existing = []) =>
    existing.filter((item) => item.id !== summary.id),
  );
  void client.invalidateQueries({ queryKey: ["skills"] });
}

/** Updates the list only. A write to the cached detail would count as a read of it. */
export function cacheSwitchedSkill(client: QueryClient, summary: SkillSummary) {
  client.setQueryData(skillListOptions(false).queryKey, (existing) =>
    existing?.map((item) => (item.id === summary.id ? summary : item)),
  );
  void client.invalidateQueries({ queryKey: ["skills"] });
}
