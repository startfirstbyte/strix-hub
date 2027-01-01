import { useState } from "react";
import type { SkillDetail, SkillFieldErrors } from "../../../lib/api";
import { skillText, type SkillText } from "./skillDraft";

/** The saved revision an editor works from, the text typed over it, and what the Hub said about that text. */
export function useSkillDraft(skill: SkillDetail | null, onEditStart: (id: number) => void) {
  const [base, setBase] = useState<SkillDetail | null>(skill);
  const [text, setText] = useState<SkillText>(() => skillText(skill));
  const [fieldErrors, setFieldErrors] = useState<SkillFieldErrors>({});
  /** The Hub's newer revision after a save that collided with it. */
  const [conflict, setConflict] = useState<SkillDetail | null>(null);
  const archived = base?.archived ?? false;

  function clearFieldError(field: keyof SkillFieldErrors) {
    setFieldErrors((prev) => ({ ...prev, [field]: undefined }));
  }

  function editText(field: keyof SkillText, value: string) {
    if (base && !archived) onEditStart(base.id);
    setText((prev) => ({ ...prev, [field]: value }));
    if (fieldErrors[field]) clearFieldError(field);
  }

  function holdConflict(latest: SkillDetail) {
    setConflict(latest);
    setFieldErrors({});
  }

  /** Starts the text over from a saved revision, dropping what belonged to the old one. */
  function startFrom(saved: SkillDetail) {
    setBase(saved);
    setText(skillText(saved));
    setFieldErrors({});
    setConflict(null);
  }

  return {
    base,
    archived,
    text,
    fieldErrors,
    conflict,
    editText,
    clearFieldError,
    showFieldErrors: setFieldErrors,
    holdConflict,
    startFrom,
  };
}
