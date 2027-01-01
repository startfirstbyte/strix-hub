import type { ReactNode } from "react";
import {
  SKILL_DESCRIPTION_MAX_CHARS,
  SKILL_INSTRUCTIONS_MAX_BYTES,
  SKILL_NAME_MAX_CHARS,
  type SkillFieldErrors,
} from "../../../lib/api";
import { countTrimmedChars, countUtf8Bytes, formatByteCount } from "./format";
import type { SkillText } from "./skillDraft";

interface FieldProps {
  value: string;
  /** What the Hub said about this field on the last save. */
  error: string | undefined;
  archived: boolean;
  onChange: (value: string) => void;
}

function controlClass(kind: string, archived: boolean, invalid: boolean): string {
  return `${kind}${archived ? " field-readonly" : ""}${invalid ? " field-invalid" : ""}`;
}

/** One labelled field with its counter, optional help and the Hub's error. */
function SkillField({ id, label, count, invalid, error, help, grow, children }: {
  id: string;
  label: string;
  count: ReactNode;
  invalid: boolean;
  error: string | undefined;
  help?: ReactNode;
  /** True for the field that takes the remaining height. */
  grow?: boolean;
  /** The input or textarea, which carries the same `id`. */
  children: ReactNode;
}) {
  return (
    <div className={grow ? "field-group field-group-grow" : "field-group"}>
      <div className="field-head">
        <label className="label" htmlFor={id}>{label}</label>
        <span className={`field-count${invalid ? " is-err" : ""}`}>{count}</span>
      </div>
      {children}
      {help}
      {error && (
        <span id={`${id}-err`} className="field-error" role="alert">
          {error}
        </span>
      )}
    </div>
  );
}

function NameField({ value, error, archived, onChange }: FieldProps) {
  const chars = countTrimmedChars(value);
  const invalid = Boolean(error) || chars > SKILL_NAME_MAX_CHARS;
  return (
    <SkillField id="skill-name" label="Name" count={<>{chars}/{SKILL_NAME_MAX_CHARS}</>} invalid={invalid} error={error}>
      <input
        id="skill-name"
        className={controlClass("field", archived, invalid)}
        value={value}
        readOnly={archived}
        aria-invalid={invalid || undefined}
        aria-describedby={error ? "skill-name-err" : undefined}
        placeholder="e.g. Concise status reply"
        onChange={(event) => onChange(event.target.value)}
      />
    </SkillField>
  );
}

function DescriptionField({ value, error, archived, onChange, switchHintId }: FieldProps & {
  /** Id of the text saying the switch needs a description, while it shows. */
  switchHintId: string | undefined;
}) {
  const chars = countTrimmedChars(value);
  const invalid = Boolean(error) || chars > SKILL_DESCRIPTION_MAX_CHARS;
  const describedBy = ["skill-description-help", error ? "skill-description-err" : null, switchHintId]
    .filter(Boolean)
    .join(" ");
  return (
    <SkillField
      id="skill-description"
      label="When to use"
      count={<>{chars}/{SKILL_DESCRIPTION_MAX_CHARS}</>}
      invalid={invalid}
      error={error}
      help={
        <span id="skill-description-help" className="field-help">
          Agents read this to decide when the skill fits.
        </span>
      }
    >
      <textarea
        id="skill-description"
        className={controlClass("field field-desc", archived, invalid)}
        rows={2}
        value={value}
        readOnly={archived}
        aria-invalid={invalid || undefined}
        aria-describedby={describedBy}
        placeholder="Describe when agents should pick this skill…"
        onChange={(event) => onChange(event.target.value)}
      />
    </SkillField>
  );
}

function InstructionsField({ value, error, archived, onChange }: FieldProps) {
  const bytes = countUtf8Bytes(value);
  const invalid = Boolean(error) || bytes > SKILL_INSTRUCTIONS_MAX_BYTES;
  return (
    <SkillField
      id="skill-instructions"
      label="Instructions (Markdown)"
      count={<>{formatByteCount(bytes)} / 32 KB</>}
      invalid={invalid}
      error={error}
      grow
    >
      <textarea
        id="skill-instructions"
        className={controlClass("field mono editor-code", archived, invalid)}
        value={value}
        readOnly={archived}
        aria-invalid={invalid || undefined}
        aria-describedby={error ? "skill-instructions-err" : undefined}
        placeholder="Write Markdown instructions for agents…"
        onChange={(event) => onChange(event.target.value)}
      />
    </SkillField>
  );
}

/** The name, When to use and instructions of a skill draft. */
export default function SkillTextFields({ text, errors, archived, switchHintId, onEdit }: {
  text: SkillText;
  errors: SkillFieldErrors;
  archived: boolean;
  switchHintId: string | undefined;
  onEdit: (field: keyof SkillText, value: string) => void;
}) {
  return (
    <>
      <NameField
        value={text.name}
        error={errors.name}
        archived={archived}
        onChange={(value) => onEdit("name", value)}
      />
      <DescriptionField
        value={text.description}
        error={errors.description}
        archived={archived}
        switchHintId={switchHintId}
        onChange={(value) => onEdit("description", value)}
      />
      <InstructionsField
        value={text.instructions}
        error={errors.instructions}
        archived={archived}
        onChange={(value) => onEdit("instructions", value)}
      />
    </>
  );
}
