import { hub, type SaveOutcome, type SkillDetail, type SkillSummary } from "../../../lib/api";
import ConflictNotice from "./ConflictNotice";
import DraftFilesSection from "./DraftFilesSection";
import FilePreviewModal from "./FilePreviewModal";
import ScriptTrustList from "./ScriptTrustList";
import {
  changedFileKinds,
  draftActions,
  draftLabel,
  hasDraftErrors,
  isDraftDirty,
  SWITCH_HINT_ID,
  switchBlocked,
} from "./skillDraft";
import { ArchivedSkillActions, DraftActions } from "./SkillEditorFooter";
import SkillEditorHeader from "./SkillEditorHeader";
import SkillErrorBar from "./SkillErrorBar";
import { DOCUMENTS_SECTION, SCRIPTS_SECTION } from "./SkillFilesSection";
import SkillTextFields from "./SkillTextFields";
import { useCopyDraft } from "./useCopyDraft";
import { useSkillDraft } from "./useSkillDraft";
import { useSkillDraftFiles } from "./useSkillDraftFiles";
import { useWriteAction } from "./useWriteAction";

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
  const writes = useWriteAction();
  const draft = useSkillDraft(skill, onEditStart);
  const { base, archived, text, fieldErrors, conflict } = draft;
  const files = useSkillDraftFiles(skill, {
    base,
    archived,
    skillLabel: draftLabel(base, text.name),
    aliveRef: writes.aliveRef,
    onEditStart,
    fieldErrors,
    clearFieldError: draft.clearFieldError,
  });
  const { docs, scripts } = files;
  const clipboard = useCopyDraft(writes.aliveRef, writes.setActionError);

  const isNew = base === null;
  const conflicted = conflict !== null;
  const dirty = isDraftDirty(base, text, docs, scripts);
  const { canSave, canDiscard } = draftActions({
    isNew,
    dirty,
    archived,
    conflicted,
    busy: writes.busy,
    readingFiles: files.readingFiles,
  });
  const blocked = switchBlocked(base, enabled);
  const revision = base?.revision ?? null;

  /** Starts the draft over from a saved revision, dropping what belonged to the old one. */
  function startFrom(saved: SkillDetail) {
    files.startFrom(saved);
    draft.startFrom(saved);
    clipboard.forget();
    writes.setActionError(null);
  }

  function applyOutcome(outcome: SaveOutcome, wasNew: boolean) {
    switch (outcome.status) {
      case "saved":
        startFrom(outcome.skill);
        onSaved(outcome.skill, wasNew);
        return;
      case "invalid":
        draft.showFieldErrors(outcome.fields);
        writes.setActionError(null);
        return;
      case "conflict":
        draft.holdConflict(outcome.skill);
        clipboard.forget();
        writes.setActionError(null);
        return;
      default: {
        const unreachable: never = outcome;
        return unreachable;
      }
    }
  }

  function submitSave() {
    if (!canSave) return;
    const current = base;
    const snapshotDocs = docs.files;
    const snapshotScripts = scripts.files;
    void writes.runAction(async () => {
      const [resolvedDocs, resolvedScripts] = await Promise.all([
        docs.resolveInputs(current, snapshotDocs),
        scripts.resolveInputs(current, snapshotScripts),
      ]);
      if (!writes.aliveRef.current) return;
      const input = { ...text, documents: resolvedDocs, scripts: resolvedScripts };
      const outcome = current
        ? await hub.editSkill(current.id, input, current.revision_id)
        : await hub.createSkill(input);
      if (!writes.aliveRef.current) return;
      applyOutcome(outcome, current === null);
    });
  }

  function discardChanges() {
    if (!canDiscard) return;
    if (base === null) {
      files.abandonReads();
      onDiscardNew();
      return;
    }
    startFrom(conflict ?? base);
    if (conflict) onLoadLatest(conflict);
  }

  function loadLatest() {
    if (!conflict) return;
    const latest = conflict;
    startFrom(latest);
    onLoadLatest(latest);
  }

  function archive() {
    if (!base || base.archived) return;
    const id = base.id;
    void writes.runAction(async () => {
      const summary = await hub.archiveSkill(id);
      if (writes.aliveRef.current) onArchived(summary);
    });
  }

  function restore() {
    if (!base || !base.archived) return;
    const id = base.id;
    void writes.runAction(async () => {
      const summary = await hub.restoreSkill(id);
      if (writes.aliveRef.current) onRestored(summary);
    });
  }

  return (
    <>
      <SkillEditorHeader
        skill={base}
        enabled={enabled}
        toggling={toggling}
        switchBlocked={blocked}
        showSavedAt={!dirty && !conflicted}
        onToggleEnabled={onToggleEnabled}
      />

      {writes.actionError && (
        <SkillErrorBar message={writes.actionError} onDismiss={() => writes.setActionError(null)} />
      )}

      {conflict && (
        <ConflictNotice
          serverSkill={conflict}
          discardedFiles={changedFileKinds(docs, scripts)}
          copied={clipboard.copied}
          busy={writes.busy}
          onLoadLatest={loadLatest}
          onCopyDraft={() => clipboard.copy(text)}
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
        <SkillTextFields
          text={text}
          errors={fieldErrors}
          archived={archived}
          switchHintId={blocked ? SWITCH_HINT_ID : undefined}
          onEdit={draft.editText}
        />

        <DraftFilesSection copy={DOCUMENTS_SECTION} draft={docs} revision={revision} archived={archived} busy={writes.busy} />

        <DraftFilesSection copy={SCRIPTS_SECTION} draft={scripts} revision={revision} archived={archived} busy={writes.busy} />

        {base && <ScriptTrustList skillId={base.id} hasScripts={base.scripts.length > 0} />}
      </div>

      <footer className="editor-foot">
        {archived ? (
          <ArchivedSkillActions busy={writes.busy} onRestore={restore} />
        ) : (
          <DraftActions
            isNew={isNew}
            dirty={dirty}
            conflicted={conflicted}
            hasErrors={hasDraftErrors(fieldErrors, docs, scripts)}
            readingFiles={files.readingFiles}
            busy={writes.busy}
            canSave={canSave}
            canDiscard={canDiscard}
            onArchive={archive}
            onDiscard={discardChanges}
            onSave={submitSave}
          />
        )}
      </footer>

      {docs.previewProps && <FilePreviewModal {...docs.previewProps} />}
      {scripts.previewProps && <FilePreviewModal {...scripts.previewProps} />}
    </>
  );
}
