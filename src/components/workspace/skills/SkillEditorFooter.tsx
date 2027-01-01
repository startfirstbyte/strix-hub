import { draftStatus } from "./skillDraft";

/** The footer of an archived skill, which can only be restored. */
export function ArchivedSkillActions({ busy, onRestore }: { busy: boolean; onRestore: () => void }) {
  return (
    <>
      <span className="muted xs">Restore this skill to edit it or turn it on again.</span>
      <button type="button" className="pri" disabled={busy} onClick={onRestore}>
        Restore
      </button>
    </>
  );
}

/** The remark beside Save on the state of the draft. */
function DraftStatus(draft: { isNew: boolean; dirty: boolean; conflicted: boolean }) {
  const status = draftStatus(draft);
  if (!status) return null;
  return (
    <span className={status.unsaved ? "doc-foot-status" : "muted xs"}>
      {status.unsaved && <i className="doc-foot-dot" aria-hidden="true" />}
      {status.note}
    </span>
  );
}

/** The footer of a draft that can be edited: Archive, its state, Discard changes and Save. */
export function DraftActions({
  isNew,
  dirty,
  conflicted,
  hasErrors,
  readingFiles,
  busy,
  canSave,
  canDiscard,
  onArchive,
  onDiscard,
  onSave,
}: {
  isNew: boolean;
  dirty: boolean;
  conflicted: boolean;
  hasErrors: boolean;
  readingFiles: number;
  busy: boolean;
  canSave: boolean;
  canDiscard: boolean;
  onArchive: () => void;
  onDiscard: () => void;
  onSave: () => void;
}) {
  return (
    <>
      {isNew ? (
        <span className="muted xs">{hasErrors ? "Fix the highlighted fields to save." : ""}</span>
      ) : (
        <button type="button" className="btn danger" disabled={busy} onClick={onArchive}>
          Archive
        </button>
      )}
      <div className="editor-foot-actions">
        <DraftStatus isNew={isNew} dirty={dirty} conflicted={conflicted} />
        {readingFiles > 0 && (
          <span className="muted xs" role="status">
            Reading files…
          </span>
        )}
        <button type="button" className="btn" disabled={!canDiscard} onClick={onDiscard}>
          Discard changes
        </button>
        <button type="button" className="pri" disabled={!canSave} onClick={onSave}>
          Save
        </button>
      </div>
    </>
  );
}
