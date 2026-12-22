import { useEffect, useRef, useState } from "react";
import {
  hub,
  SKILL_DESCRIPTION_MAX_CHARS,
  SKILL_INSTRUCTIONS_MAX_BYTES,
  SKILL_NAME_MAX_CHARS,
  type SaveOutcome,
  type SkillDetail,
  type SkillFieldErrors,
  type SkillSummary,
} from "../../../lib/api";
import { DOCUMENT_KIND, SCRIPT_KIND } from "./draftFiles";
import FilePreviewModal from "./FilePreviewModal";
import { countTrimmedChars, countUtf8Bytes, formatByteCount, formatSkillDateTime } from "./format";
import ScriptTrustList from "./ScriptTrustList";
import SkillFilesSection, { DOCUMENTS_SECTION, SCRIPTS_SECTION } from "./SkillFilesSection";
import SkillSwitch, { needsDescription, NEEDS_DESCRIPTION_HINT } from "./SkillSwitch";
import { useDraftFiles } from "./useDraftFiles";

export interface SkillEditorProps {
  skill: SkillDetail | null;
  /** Whether the saved skill is on. It comes from the list state, so a draft never changes it. */
  enabled: boolean;
  /** True while a switch request runs, so the switch cannot be clicked twice. */
  toggling: boolean;
  onToggleEnabled: (skill: Pick<SkillSummary, "id" | "name">, enabled: boolean) => void;
  onEditStart: (id: number) => void;
  onSaved: (skill: SkillDetail, wasNew: boolean) => void;
  onLoadLatest: (skill: SkillDetail) => void;
  onArchived: (summary: SkillSummary) => void;
  onRestored: (summary: SkillSummary) => void;
  onDiscardNew: () => void;
}

const SWITCH_HINT_ID = "skill-switch-hint";

function ConflictNotice({
  serverSkill,
  discardedFiles,
  copied,
  busy,
  onLoadLatest,
  onCopyDraft,
}: {
  serverSkill: SkillDetail;
  /** What draft file changes Load latest would discard: "document", "script", "document and script", or "". */
  discardedFiles: string;
  copied: boolean;
  busy: boolean;
  onLoadLatest: () => void;
  onCopyDraft: () => void;
}) {
  return (
    <div className="notice" role="alert">
      <svg
        width="18"
        height="18"
        viewBox="0 0 24 24"
        fill="none"
        stroke="currentColor"
        strokeWidth={1.75}
        strokeLinecap="round"
        strokeLinejoin="round"
        aria-hidden="true"
        style={{ flex: "none", marginTop: 2 }}
      >
        <path d="M10.3 3.9 1.8 18a2 2 0 0 0 1.7 3h17a2 2 0 0 0 1.7-3L13.7 3.9a2 2 0 0 0-3.4 0z" />
        <path d="M12 9v4M12 17h.01" />
      </svg>
      <div className="notice-body">
        <span className="small">
          This skill changed since you opened it. It is now revision {serverSkill.revision}. Your draft is kept.
          {discardedFiles
            ? ` Load latest will discard your unsaved text and draft ${discardedFiles} changes.`
            : " Load latest will discard your unsaved draft changes."}
        </span>
        <div className="notice-actions">
          <button type="button" className="btn-sm" disabled={busy} onClick={onLoadLatest}>
            Load latest
          </button>
          <button type="button" className="btn-sm" disabled={busy} onClick={onCopyDraft}>
            {copied ? "Draft copied" : "Copy my draft"}
          </button>
        </div>
      </div>
    </div>
  );
}

/**
 * Keyed editor leaf for creating, editing, or viewing one skill.
 * Per-keystroke draft state lives here so typing does not re-render the list pane.
 */
export default function SkillEditor({
  skill,
  enabled,
  toggling,
  onToggleEnabled,
  onEditStart,
  onSaved,
  onLoadLatest,
  onArchived,
  onRestored,
  onDiscardNew,
}: SkillEditorProps) {
  const [base, setBase] = useState<SkillDetail | null>(skill);
  const [name, setName] = useState(skill?.name ?? "");
  const [description, setDescription] = useState(skill?.description ?? "");
  const [instructions, setInstructions] = useState(skill?.instructions ?? "");
  const [fieldErrors, setFieldErrors] = useState<SkillFieldErrors>({});
  const [conflict, setConflict] = useState<SkillDetail | null>(null);
  const [copiedDraft, setCopiedDraft] = useState(false);
  const [actionError, setActionError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  /** Files picked with Add or Replace whose bytes are still being read. Save waits for them. */
  const [readingFiles, setReadingFiles] = useState(0);
  const writingRef = useRef(false);
  const aliveRef = useRef(true);
  const draftEpochRef = useRef(0);

  useEffect(() => {
    aliveRef.current = true;
    return () => {
      aliveRef.current = false;
    };
  }, []);

  const archived = base?.archived ?? false;
  const isNew = base === null;
  const fileHost = {
    base,
    archived,
    skillLabel: base ? base.name : name.trim() || "New skill",
    aliveRef,
    epochRef: draftEpochRef,
    onReadingChange: (delta: number) => setReadingFiles((count) => count + delta),
    onEditStart,
  };
  const docs = useDraftFiles(DOCUMENT_KIND, skill?.documents, {
    ...fileHost,
    hubErrors: fieldErrors.documents,
    clearHubErrors: () => setFieldErrors((prev) => ({ ...prev, documents: undefined })),
  });
  const scripts = useDraftFiles(SCRIPT_KIND, skill?.scripts, {
    ...fileHost,
    hubErrors: fieldErrors.scripts,
    clearHubErrors: () => setFieldErrors((prev) => ({ ...prev, scripts: undefined })),
  });
  const filesDirty = docs.dirty || scripts.dirty;
  const dirty = isNew
    ? name.length > 0 ||
      description.length > 0 ||
      instructions.length > 0 ||
      docs.files.length > 0 ||
      scripts.files.length > 0
    : name.trim() !== base.name ||
      description.trim() !== base.description ||
      instructions !== base.instructions ||
      filesDirty;
  const discardedFiles = [docs.dirty ? "document" : null, scripts.dirty ? "script" : null]
    .filter(Boolean)
    .join(" and ");
  const hasFileErrors = docs.errors.length > 0 || scripts.errors.length > 0;

  const nameChars = countTrimmedChars(name);
  const descriptionChars = countTrimmedChars(description);
  const instructionsBytes = countUtf8Bytes(instructions);
  const nameInvalid = Boolean(fieldErrors.name) || nameChars > SKILL_NAME_MAX_CHARS;
  const descriptionInvalid =
    Boolean(fieldErrors.description) || descriptionChars > SKILL_DESCRIPTION_MAX_CHARS;
  const instructionsInvalid =
    Boolean(fieldErrors.instructions) || instructionsBytes > SKILL_INSTRUCTIONS_MAX_BYTES;
  const canSave = !busy && !archived && conflict === null && readingFiles === 0 && (isNew || dirty);
  const canDiscard = !busy && !archived && (isNew || dirty || conflict !== null);

  function applyOutcome(outcome: SaveOutcome, wasNew: boolean) {
    switch (outcome.status) {
      case "saved":
        draftEpochRef.current += 1;
        setBase(outcome.skill);
        setName(outcome.skill.name);
        setDescription(outcome.skill.description);
        setInstructions(outcome.skill.instructions);
        docs.reset(outcome.skill.documents);
        scripts.reset(outcome.skill.scripts);
        setFieldErrors({});
        setConflict(null);
        setCopiedDraft(false);
        setActionError(null);
        onSaved(outcome.skill, wasNew);
        return;
      case "invalid":
        setFieldErrors(outcome.fields);
        setActionError(null);
        return;
      case "conflict":
        setConflict(outcome.skill);
        setFieldErrors({});
        setCopiedDraft(false);
        setActionError(null);
        return;
      default: {
        const unreachable: never = outcome;
        return unreachable;
      }
    }
  }

  async function runAction(work: () => Promise<void>) {
    if (writingRef.current) return;
    writingRef.current = true;
    setBusy(true);
    setActionError(null);
    try {
      await work();
    } catch (error) {
      if (aliveRef.current) setActionError(String(error));
    } finally {
      writingRef.current = false;
      if (aliveRef.current) setBusy(false);
    }
  }

  function submitSave() {
    if (!canSave) return;
    const current = base;
    const snapshotDocs = docs.files;
    const snapshotScripts = scripts.files;
    void runAction(async () => {
      const [resolvedDocs, resolvedScripts] = await Promise.all([
        docs.resolveInputs(current, snapshotDocs),
        scripts.resolveInputs(current, snapshotScripts),
      ]);
      if (!aliveRef.current) return;
      const draft = { name, description, instructions, documents: resolvedDocs, scripts: resolvedScripts };
      const outcome = current
        ? await hub.editSkill(current.id, draft, current.revision_id)
        : await hub.createSkill(draft);
      if (!aliveRef.current) return;
      applyOutcome(outcome, current === null);
    });
  }

  function discardChanges() {
    if (!canDiscard) return;
    if (base === null) {
      draftEpochRef.current += 1;
      onDiscardNew();
      return;
    }
    const target = conflict ?? base;
    draftEpochRef.current += 1;
    setBase(target);
    setName(target.name);
    setDescription(target.description);
    setInstructions(target.instructions);
    docs.reset(target.documents);
    scripts.reset(target.scripts);
    setFieldErrors({});
    setConflict(null);
    setCopiedDraft(false);
    setActionError(null);
    if (conflict) onLoadLatest(conflict);
  }

  function loadLatest() {
    if (!conflict) return;
    const latest = conflict;
    draftEpochRef.current += 1;
    setBase(latest);
    setName(latest.name);
    setDescription(latest.description);
    setInstructions(latest.instructions);
    docs.reset(latest.documents);
    scripts.reset(latest.scripts);
    setFieldErrors({});
    setConflict(null);
    setCopiedDraft(false);
    setActionError(null);
    onLoadLatest(latest);
  }

  function copyMyDraft() {
    const payload = [name.trim(), description.trim(), instructions]
      .filter((part) => part.length > 0)
      .join("\n\n");
    const clipboard = globalThis.navigator?.clipboard;
    if (!clipboard?.writeText) {
      setActionError("Clipboard is unavailable in this window.");
      return;
    }
    void clipboard.writeText(payload).then(
      () => {
        if (aliveRef.current) {
          setCopiedDraft(true);
          setActionError(null);
        }
      },
      (error: unknown) => {
        if (aliveRef.current) setActionError(`Could not copy draft: ${String(error)}`);
      },
    );
  }

  function archive() {
    if (!base || base.archived) return;
    const id = base.id;
    void runAction(async () => {
      const summary = await hub.archiveSkill(id);
      if (aliveRef.current) onArchived(summary);
    });
  }

  function restore() {
    if (!base || !base.archived) return;
    const id = base.id;
    void runAction(async () => {
      const summary = await hub.restoreSkill(id);
      if (aliveRef.current) onRestored(summary);
    });
  }

  const switchNeedsDescription =
    base !== null && !archived && needsDescription({ description: base.description, enabled });
  const descriptionDescribedBy = [
    "skill-description-help",
    fieldErrors.description ? "skill-description-err" : null,
    switchNeedsDescription ? SWITCH_HINT_ID : null,
  ]
    .filter(Boolean)
    .join(" ");

  const footerNote = conflict
    ? "Unsaved changes · Copy your draft if you need it, then load the latest revision to continue."
    : dirty
      ? "Unsaved changes"
      : isNew &&
          (fieldErrors.name ||
            fieldErrors.description ||
            fieldErrors.instructions ||
            hasFileErrors)
        ? "Fix the highlighted fields to save."
        : null;

  return (
    <>
      <header className="editor-head">
        <div className="editor-title">
          <h2>{base ? base.name : "New skill"}</h2>
          <span className="chip plain">{base ? `Revision ${base.revision}` : "Draft"}</span>
          {archived && <span className="chip">Archived</span>}
          {base?.proposed_by && <span className="chip">Proposed by {base.proposed_by}</span>}
        </div>
        {archived && <span className="muted xs">Read-only</span>}
        {!archived && base && (
          <div className="editor-head-meta">
            {!dirty && !conflict && (
              <span className="muted xs">Saved · {formatSkillDateTime(base.updated_at)}</span>
            )}
            <div className="editor-switch-group">
              <div className="editor-switch-row">
                <span className="editor-switch-label">{enabled ? "On" : "Off"}</span>
                <SkillSwitch
                  name={base.name}
                  enabled={enabled}
                  disabled={toggling || switchNeedsDescription}
                  describedBy={switchNeedsDescription ? SWITCH_HINT_ID : undefined}
                  onToggle={() => onToggleEnabled(base, !enabled)}
                />
              </div>
              {switchNeedsDescription && (
                <span id={SWITCH_HINT_ID} className="editor-switch-hint">
                  {NEEDS_DESCRIPTION_HINT}
                </span>
              )}
            </div>
          </div>
        )}
      </header>

      {actionError && (
        <div className="row skill-error-bar" role="alert">
          <span className="small err">{actionError}</span>
          <button type="button" className="btn-sm" onClick={() => setActionError(null)}>
            Dismiss
          </button>
        </div>
      )}

      {conflict && (
        <ConflictNotice
          serverSkill={conflict}
          discardedFiles={discardedFiles}
          copied={copiedDraft}
          busy={busy}
          onLoadLatest={loadLatest}
          onCopyDraft={copyMyDraft}
        />
      )}

      {archived && (
        <div className="doc-archived-banner">
          <p>
            Archived skills are not offered to agents. Revision history, reference documents, scripts, and the
            on/off switch are kept.
          </p>
        </div>
      )}

      <div className="editor-body">
        <div className="field-group">
          <div className="field-head">
            <label className="label" htmlFor="skill-name">Name</label>
            <span className={`field-count${nameInvalid ? " is-err" : ""}`}>
              {nameChars}/{SKILL_NAME_MAX_CHARS}
            </span>
          </div>
          <input
            id="skill-name"
            className={`field${archived ? " field-readonly" : ""}${nameInvalid ? " field-invalid" : ""}`}
            value={name}
            readOnly={archived}
            aria-invalid={nameInvalid || undefined}
            aria-describedby={fieldErrors.name ? "skill-name-err" : undefined}
            placeholder="e.g. Concise status reply"
            onChange={(event) => {
              if (base && !archived) onEditStart(base.id);
              setName(event.target.value);
              if (fieldErrors.name) setFieldErrors((prev) => ({ ...prev, name: undefined }));
            }}
          />
          {fieldErrors.name && (
            <span id="skill-name-err" className="field-error" role="alert">
              {fieldErrors.name}
            </span>
          )}
        </div>

        <div className="field-group">
          <div className="field-head">
            <label className="label" htmlFor="skill-description">When to use</label>
            <span className={`field-count${descriptionInvalid ? " is-err" : ""}`}>
              {descriptionChars}/{SKILL_DESCRIPTION_MAX_CHARS}
            </span>
          </div>
          <textarea
            id="skill-description"
            className={`field field-desc${archived ? " field-readonly" : ""}${descriptionInvalid ? " field-invalid" : ""}`}
            rows={2}
            value={description}
            readOnly={archived}
            aria-invalid={descriptionInvalid || undefined}
            aria-describedby={descriptionDescribedBy}
            placeholder="Describe when agents should pick this skill…"
            onChange={(event) => {
              if (base && !archived) onEditStart(base.id);
              setDescription(event.target.value);
              if (fieldErrors.description) setFieldErrors((prev) => ({ ...prev, description: undefined }));
            }}
          />
          <span id="skill-description-help" className="field-help">
            Agents read this to decide when the skill fits.
          </span>
          {fieldErrors.description && (
            <span id="skill-description-err" className="field-error" role="alert">
              {fieldErrors.description}
            </span>
          )}
        </div>

        <div className="field-group field-group-grow">
          <div className="field-head">
            <label className="label" htmlFor="skill-instructions">Instructions (Markdown)</label>
            <span className={`field-count${instructionsInvalid ? " is-err" : ""}`}>
              {formatByteCount(instructionsBytes)} / 32 KB
            </span>
          </div>
          <textarea
            id="skill-instructions"
            className={`field mono editor-code${archived ? " field-readonly" : ""}${instructionsInvalid ? " field-invalid" : ""}`}
            value={instructions}
            readOnly={archived}
            aria-invalid={instructionsInvalid || undefined}
            aria-describedby={fieldErrors.instructions ? "skill-instructions-err" : undefined}
            placeholder="Write Markdown instructions for agents…"
            onChange={(event) => {
              if (base && !archived) onEditStart(base.id);
              setInstructions(event.target.value);
              if (fieldErrors.instructions) {
                setFieldErrors((prev) => ({ ...prev, instructions: undefined }));
              }
            }}
          />
          {fieldErrors.instructions && (
            <span id="skill-instructions-err" className="field-error" role="alert">
              {fieldErrors.instructions}
            </span>
          )}
        </div>

        <SkillFilesSection
          copy={DOCUMENTS_SECTION}
          files={docs.files}
          errors={docs.errors}
          archived={archived}
          busy={busy}
          nextRevision={base ? base.revision + 1 : null}
          currentRevision={base ? base.revision : null}
          onAddFiles={docs.addFiles}
          onReplaceFile={docs.replaceFile}
          onRemove={docs.removeFile}
          onUndoRemove={docs.undoRemove}
          onPreview={docs.openPreview}
        />

        <SkillFilesSection
          copy={SCRIPTS_SECTION}
          files={scripts.files}
          errors={scripts.errors}
          archived={archived}
          busy={busy}
          nextRevision={base ? base.revision + 1 : null}
          currentRevision={base ? base.revision : null}
          onAddFiles={scripts.addFiles}
          onReplaceFile={scripts.replaceFile}
          onRemove={scripts.removeFile}
          onUndoRemove={scripts.undoRemove}
          onPreview={scripts.openPreview}
        />

        {base && <ScriptTrustList skillId={base.id} hasScripts={base.scripts.length > 0} />}
      </div>

      <footer className="editor-foot">
        {archived ? (
          <>
            <span className="muted xs">Restore this skill to edit it or turn it on again.</span>
            <button type="button" className="pri" disabled={busy} onClick={restore}>
              Restore
            </button>
          </>
        ) : (
          <>
            {base ? (
              <button type="button" className="btn danger" disabled={busy} onClick={archive}>
                Archive
              </button>
            ) : (
              <span className="muted xs">
                {fieldErrors.name ||
                fieldErrors.description ||
                fieldErrors.instructions ||
                hasFileErrors
                  ? "Fix the highlighted fields to save."
                  : ""}
              </span>
            )}
            <div className="editor-foot-actions">
              {footerNote && base && (
                <span className={dirty && !conflict ? "doc-foot-status" : "muted xs"}>
                  {dirty && !conflict && <i className="doc-foot-dot" aria-hidden="true" />}
                  {footerNote}
                </span>
              )}
              {!base && dirty && (
                <span className="doc-foot-status">
                  <i className="doc-foot-dot" aria-hidden="true" />
                  Unsaved changes
                </span>
              )}
              {readingFiles > 0 && (
                <span className="muted xs" role="status">
                  Reading files…
                </span>
              )}
              <button type="button" className="btn" disabled={!canDiscard} onClick={discardChanges}>
                Discard changes
              </button>
              <button type="button" className="pri" disabled={!canSave} onClick={submitSave}>
                Save
              </button>
            </div>
          </>
        )}
      </footer>

      {docs.previewProps && <FilePreviewModal {...docs.previewProps} />}
      {scripts.previewProps && <FilePreviewModal {...scripts.previewProps} />}
    </>
  );
}
