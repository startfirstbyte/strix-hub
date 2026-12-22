import { call } from "./client.ts";

/** Longest skill name, counted in Unicode scalar values after trimming (matches Hub). */
export const SKILL_NAME_MAX_CHARS = 80;
/** Largest skill instructions text, in UTF-8 bytes (matches Hub). */
export const SKILL_INSTRUCTIONS_MAX_BYTES = 32 * 1024;
/** Longest "When to use" text, counted in Unicode scalar values after trimming (matches Hub). */
export const SKILL_DESCRIPTION_MAX_CHARS = 300;
/** Largest single reference document, in UTF-8 bytes (matches Hub). */
export const SKILL_DOCUMENT_MAX_BYTES = 64 * 1024;
/** Largest total size of all reference documents in one revision, in UTF-8 bytes (matches Hub). */
export const SKILL_REVISION_DOCUMENTS_MAX_BYTES = 256 * 1024;
/** Most reference documents allowed in one revision (matches Hub). */
export const SKILL_REVISION_DOCUMENTS_MAX = 10;
/** Longest reference document name, in Unicode scalar values after trimming (matches Hub). */
export const SKILL_DOCUMENT_NAME_MAX_CHARS = 120;
/** Allowed reference document file extensions (matches Hub). */
export const SKILL_DOCUMENT_EXTENSIONS = [".md", ".txt", ".csv", ".json"] as const;

/** Largest single bundled script, in UTF-8 bytes (matches Hub). */
export const SKILL_SCRIPT_MAX_BYTES = 16 * 1024;
/** Most bundled scripts allowed in one revision (matches Hub). */
export const SKILL_REVISION_SCRIPTS_MAX = 5;
/** Longest script name, in Unicode scalar values after trimming (same rule as documents). */
export const SKILL_SCRIPT_NAME_MAX_CHARS = SKILL_DOCUMENT_NAME_MAX_CHARS;
/** Allowed script file extensions (matches Hub). */
export const SKILL_SCRIPT_EXTENSIONS = [".sh", ".ps1", ".py", ".js", ".mjs", ".cjs"] as const;

/** Programs the Hub can run a script with. Mirrors the Rust interpreter enum. */
export type ScriptInterpreter = "sh" | "pwsh" | "python" | "node";

/** The interpreter the Hub picks for each allowed script extension. */
export const SKILL_SCRIPT_INTERPRETERS: Record<(typeof SKILL_SCRIPT_EXTENSIONS)[number], ScriptInterpreter> = {
  ".sh": "sh",
  ".ps1": "pwsh",
  ".py": "python",
  ".js": "node",
  ".mjs": "node",
  ".cjs": "node",
};

/** A file the user attaches to a skill revision: a reference document or a script. */
export interface SkillFileInput {
  name: string;
  content: string;
}

export type SkillDocumentInput = SkillFileInput;
export type SkillScriptInput = SkillFileInput;

export interface SkillDocumentMeta {
  id: number;
  name: string;
  media_type: string;
  size_bytes: number;
  sha256: string;
}

export interface SkillDocument extends SkillDocumentMeta {
  content: string;
}

export interface SkillScriptMeta {
  id: number;
  name: string;
  interpreter: ScriptInterpreter;
  size_bytes: number;
  sha256: string;
}

export interface SkillScript extends SkillScriptMeta {
  content: string;
}

export interface SkillDraft {
  name: string;
  /** The "When to use" text agents read to decide whether the skill fits. */
  description: string;
  instructions: string;
  /** Full document set to store on the revision; omitting it removes documents on save. */
  documents?: SkillDocumentInput[];
  /** Full script set to store on the revision; omitting it removes scripts on save. */
  scripts?: SkillScriptInput[];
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
  /** Number of reference documents attached to this revision. */
  document_count: number;
  /** Number of scripts bundled with this revision. */
  script_count: number;
}

export interface SkillDetail extends SkillSummary {
  instructions: string;
  documents: SkillDocumentMeta[];
  scripts: SkillScriptMeta[];
  /** When the skill was first created, in Unix seconds. */
  created_at: number;
}

export interface SkillFieldErrors {
  name?: string;
  description?: string;
  instructions?: string;
  documents?: string[];
  scripts?: string[];
}

/** A script a project always allows: it runs without a card until it changes or is revoked. */
export interface SkillScriptTrust {
  id: number;
  project_id: number;
  project_name: string;
  script_name: string;
  sha256: string;
  /** When the user allowed it, in Unix seconds. */
  created_at: number;
}

export type SaveOutcome =
  | { status: "saved"; skill: SkillDetail }
  | { status: "invalid"; fields: SkillFieldErrors }
  | { status: "conflict"; skill: SkillDetail };

export const skillsApi = {
  skills: (archived = false) =>
    call<SkillSummary[]>("GET", `/skills?archived=${archived ? "true" : "false"}`),
  skill: (id: number) => call<SkillDetail>("GET", `/skills/${id}`),
  skillRevision: (id: number, revision: number) =>
    call<SkillDetail>("GET", `/skills/${id}/revisions/${revision}`),
  skillDocument: (id: number, revision: number, documentId: number) =>
    call<SkillDocument>("GET", `/skills/${id}/revisions/${revision}/documents/${documentId}`),
  skillScript: (id: number, revision: number, scriptId: number) =>
    call<SkillScript>("GET", `/skills/${id}/revisions/${revision}/scripts/${scriptId}`),
  createSkill: (draft: SkillDraft) => call<SaveOutcome>("POST", "/skills", draft),
  editSkill: (id: number, draft: SkillDraft, baseRevisionId: number) =>
    call<SaveOutcome>("POST", `/skills/${id}`, {
      name: draft.name,
      description: draft.description,
      instructions: draft.instructions,
      ...(draft.documents !== undefined ? { documents: draft.documents } : {}),
      ...(draft.scripts !== undefined ? { scripts: draft.scripts } : {}),
      base_revision_id: baseRevisionId,
    }),
  archiveSkill: (id: number) => call<SkillSummary>("POST", `/skills/${id}/archive`, {}),
  restoreSkill: (id: number) => call<SkillSummary>("POST", `/skills/${id}/restore`, {}),
  setSkillEnabled: (id: number, enabled: boolean) =>
    call<SkillSummary>("POST", `/skills/${id}/enabled`, { enabled }),
  skillScriptTrusts: (skillId: number) => call<SkillScriptTrust[]>("GET", `/skills/${skillId}/script-trusts`),
  revokeSkillScriptTrust: (id: number) => call("DELETE", `/skill-script-trusts/${id}`),
};
