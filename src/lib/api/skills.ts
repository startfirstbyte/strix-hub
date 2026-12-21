import { call } from "./client.ts";

/** Longest skill name, counted in Unicode scalar values after trimming (matches Hub). */
export const SKILL_NAME_MAX_CHARS = 80;
/** Largest skill instructions text, in UTF-8 bytes (matches Hub). */
export const SKILL_INSTRUCTIONS_MAX_BYTES = 32 * 1024;
/** Longest "When to use" text, counted in Unicode scalar values after trimming (matches Hub). */
export const SKILL_DESCRIPTION_MAX_CHARS = 300;

export interface SkillDraft {
  name: string;
  /** The "When to use" text agents read to decide whether the skill fits. */
  description: string;
  instructions: string;
}

export interface SkillSummary {
  id: number;
  name: string;
  /** The "When to use" text; empty when the skill has none yet. */
  description: string;
  /** Whether agents may choose this skill. Only a skill with a description can be on. */
  enabled: boolean;
  revision: number;
  revision_id: number;
  archived: boolean;
  /** When the current revision was saved, in Unix seconds. */
  updated_at: number;
  /** Label of the agent that proposed the skill; null when the user made it. */
  proposed_by: string | null;
}

export interface SkillDetail extends SkillSummary {
  instructions: string;
  /** When the skill was first created, in Unix seconds. */
  created_at: number;
}

export interface SkillFieldErrors {
  name?: string;
  description?: string;
  instructions?: string;
}

export type SaveOutcome =
  | { status: "saved"; skill: SkillDetail }
  | { status: "invalid"; fields: SkillFieldErrors }
  | { status: "conflict"; skill: SkillDetail };

export const skillsApi = {
  skills: (archived = false) =>
    call<SkillSummary[]>("GET", `/skills?archived=${archived ? "true" : "false"}`),
  skill: (id: number) => call<SkillDetail>("GET", `/skills/${id}`),
  createSkill: (draft: SkillDraft) => call<SaveOutcome>("POST", "/skills", draft),
  editSkill: (id: number, draft: SkillDraft, baseRevisionId: number) =>
    call<SaveOutcome>("POST", `/skills/${id}`, {
      name: draft.name,
      description: draft.description,
      instructions: draft.instructions,
      base_revision_id: baseRevisionId,
    }),
  archiveSkill: (id: number) => call<SkillSummary>("POST", `/skills/${id}/archive`, {}),
  restoreSkill: (id: number) => call<SkillSummary>("POST", `/skills/${id}/restore`, {}),
  setSkillEnabled: (id: number, enabled: boolean) =>
    call<SkillSummary>("POST", `/skills/${id}/enabled`, { enabled }),
};
