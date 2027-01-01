import type { SkillDetail, SkillFieldErrors } from "../../../lib/api";
import { needsDescription } from "./SkillSwitch";

/** Id of the text under the editor's switch that says why it is disabled. */
export const SWITCH_HINT_ID = "skill-switch-hint";

/** The text fields of a draft. */
export interface SkillText {
  name: string;
  description: string;
  instructions: string;
}

/** What the editor knows about one kind of draft file. */
interface DraftFileState {
  files: readonly unknown[];
  dirty: boolean;
  errors: readonly string[];
}

/** The text an editor shows for a saved skill, or for a new one. */
export function skillText(skill: SkillDetail | null): SkillText {
  return {
    name: skill?.name ?? "",
    description: skill?.description ?? "",
    instructions: skill?.instructions ?? "",
  };
}

/** The name the draft goes by before and after its first save. */
export function draftLabel(base: SkillDetail | null, name: string): string {
  if (base) return base.name;
  return name.trim() || "New skill";
}

/** True while the saved skill is off for lack of a description, so its switch cannot turn it on. */
export function switchBlocked(base: SkillDetail | null, enabled: boolean): boolean {
  return base !== null && !base.archived && needsDescription({ description: base.description, enabled });
}

/** Whether a draft differs from its saved revision or, for a new skill, holds anything. */
export function isDraftDirty(
  base: SkillDetail | null,
  text: SkillText,
  docs: DraftFileState,
  scripts: DraftFileState,
): boolean {
  if (base === null) {
    return [text.name, text.description, text.instructions, docs.files, scripts.files].some((part) => part.length > 0);
  }
  return (
    text.name.trim() !== base.name ||
    text.description.trim() !== base.description ||
    text.instructions !== base.instructions ||
    docs.dirty ||
    scripts.dirty
  );
}

/** Which draft file changes Load latest would discard: "document", "script", "document and script", or "". */
export function changedFileKinds(docs: DraftFileState, scripts: DraftFileState): string {
  return [docs.dirty ? "document" : null, scripts.dirty ? "script" : null].filter(Boolean).join(" and ");
}

/** Whether a field or a file of the draft has an error to fix. */
export function hasDraftErrors(fieldErrors: SkillFieldErrors, docs: DraftFileState, scripts: DraftFileState): boolean {
  return Boolean(
    fieldErrors.name ||
      fieldErrors.description ||
      fieldErrors.instructions ||
      docs.errors.length > 0 ||
      scripts.errors.length > 0,
  );
}

/** Whether the footer lets the user save or discard the draft right now. */
export function draftActions(draft: {
  isNew: boolean;
  dirty: boolean;
  archived: boolean;
  conflicted: boolean;
  busy: boolean;
  readingFiles: number;
}): { canSave: boolean; canDiscard: boolean } {
  const { isNew, dirty, conflicted } = draft;
  const writable = !draft.busy && !draft.archived;
  return {
    canSave: writable && !conflicted && draft.readingFiles === 0 && (isNew || dirty),
    canDiscard: writable && (isNew || dirty || conflicted),
  };
}

/** The footer's remark on the draft, if any; `unsaved` marks it with the unsaved dot. */
export function draftStatus({ isNew, dirty, conflicted }: {
  isNew: boolean;
  dirty: boolean;
  conflicted: boolean;
}): { note: string; unsaved: boolean } | null {
  if (conflicted && !isNew) {
    return {
      note: "Unsaved changes · Copy your draft if you need it, then load the latest revision to continue.",
      unsaved: false,
    };
  }
  return dirty ? { note: "Unsaved changes", unsaved: true } : null;
}

/** What Copy my draft puts on the clipboard. */
export function draftClipboardText(text: SkillText): string {
  return [text.name.trim(), text.description.trim(), text.instructions]
    .filter((part) => part.length > 0)
    .join("\n\n");
}
