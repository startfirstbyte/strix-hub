import { call } from "./client.ts";

/** Longest skill name, counted in Unicode scalar values after trimming (matches Hub). */
export const SKILL_NAME_MAX_CHARS = 80;
/** Largest skill instructions text, in UTF-8 bytes (matches Hub). */
export const SKILL_INSTRUCTIONS_MAX_BYTES = 32 * 1024;

export interface SkillDraft {
  name: string;
  instructions: string;
}

export interface SkillSummary {
  id: number;
  name: string;
  revision: number;
  revision_id: number;
  archived: boolean;
  /** When the current revision was saved, in Unix seconds. */
  updated_at: number;
}

export interface SkillDetail extends SkillSummary {
  instructions: string;
  /** When the skill was first created, in Unix seconds. */
  created_at: number;
}

export interface SkillFieldErrors {
  name?: string;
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
      instructions: draft.instructions,
      base_revision_id: baseRevisionId,
    }),
  archiveSkill: (id: number) => call<SkillSummary>("POST", `/skills/${id}/archive`, {}),
  restoreSkill: (id: number) => call<SkillSummary>("POST", `/skills/${id}/restore`, {}),
};
