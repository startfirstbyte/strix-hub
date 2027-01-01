import { useRef } from "react";
import { SKILL_REVISION_DOCUMENTS_MAX_BYTES, SKILL_SCRIPT_EXTENSIONS } from "../../../lib/api";
import { Icon } from "../../../lib/icons";
import {
  activeDraftFiles,
  DOCUMENT_KIND,
  fileName,
  fileSizeBytes,
  formatFileSize,
  hasFileChanges,
  SCRIPT_KIND,
  totalDraftBytes,
  type DraftFile,
  type FileKind,
  type FileMeta,
} from "./draftFiles";

/** The wording and limits that tell the reference documents section from the scripts section. */
export interface FileSectionCopy {
  kind: FileKind;
  /** Prefix for element ids, so two sections on one screen do not share them. */
  idPrefix: string;
  title: string;
  addButton: string;
  /** Names the file picker for assistive tech: "Add <pickerLabel> file". */
  pickerLabel: string;
  listLabel: string;
  counter: (activeCount: number, totalBytes: number) => string;
  /** Policy text shown above the limits hint, for a section whose files carry a risk. */
  note?: string;
  limitsHint: string;
  pendingHint: (nextRevision: number) => string;
  archivedHint: (currentRevision: number) => string;
}

export const DOCUMENTS_SECTION: FileSectionCopy = {
  kind: DOCUMENT_KIND,
  idPrefix: "docs",
  title: "Reference documents",
  addButton: "Add document",
  pickerLabel: "reference document",
  listLabel: "reference documents",
  counter: (count, bytes) =>
    `${count} of ${DOCUMENT_KIND.maxCount} · ${formatFileSize(bytes)} of ${formatFileSize(SKILL_REVISION_DOCUMENTS_MAX_BYTES)}`,
  limitsHint: "Agents get these files when they load this skill. Supported: .md, .txt, .csv, .json · up to 64 KB each.",
  pendingHint: (next) =>
    `Agents get these files when they load this skill. Document changes take effect when you save revision ${next}.`,
  archivedHint: (current) => `Documents kept on Revision ${current}. Select a file to preview its content.`,
};

export const SCRIPTS_SECTION: FileSectionCopy = {
  kind: SCRIPT_KIND,
  idPrefix: "scripts",
  title: "Scripts",
  addButton: "Add script",
  pickerLabel: "script",
  listLabel: "scripts",
  counter: (count) => `${count} / ${SCRIPT_KIND.maxCount}`,
  note: "Agents run a script only with hub_skill_run. Strix asks you before a run unless you always allow that script in the project, and runs it in the project folder outside the provider's sandbox. Agents can also ask to add a script. Strix saves it only if you allow it.",
  limitsHint: `Supported: ${SKILL_SCRIPT_EXTENSIONS.join(", ")} · up to ${formatFileSize(SCRIPT_KIND.maxBytes)} each.`,
  pendingHint: (next) => `Script changes take effect when you save revision ${next}.`,
  archivedHint: (current) => `Scripts kept on Revision ${current}. Select a file to preview its content.`,
};

export interface SkillFilesSectionProps<M extends FileMeta> {
  copy: FileSectionCopy;
  files: readonly DraftFile<M>[];
  errors: readonly string[];
  archived: boolean;
  busy: boolean;
  nextRevision: number | null;
  currentRevision: number | null;
  onAddFiles: (files: FileList) => void;
  onReplaceFile: (key: string, file: File) => void;
  onRemove: (key: string) => void;
  onUndoRemove: (key: string) => void;
  onPreview: (file: DraftFile<M>) => void;
}

function rowClassName(file: DraftFile, archived: boolean): string {
  if (archived) return "doc-row is-readonly";
  switch (file.status) {
    case "new":
      return "doc-row is-new";
    case "replaced":
      return "doc-row is-replaced";
    case "removed":
      return "doc-row is-removed";
    case "saved":
      return "doc-row";
    default: {
      const unreachable: never = file;
      return unreachable;
    }
  }
}

type SectionHintProps = Pick<
  SkillFilesSectionProps<FileMeta>,
  "copy" | "archived" | "nextRevision" | "currentRevision"
> & {
  atCountLimit: boolean;
  limitReasonId: string;
  hasChanges: boolean;
};

/** The line above the list: what a change there does, or why no file can be added. */
function SectionHint({
  copy,
  archived,
  nextRevision,
  currentRevision,
  atCountLimit,
  limitReasonId,
  hasChanges,
}: SectionHintProps) {
  if (archived) return <span className="field-help">{copy.archivedHint(currentRevision ?? 1)}</span>;
  if (atCountLimit) {
    return (
      <span id={limitReasonId} className="doc-limit-hint">
        {copy.kind.countLimitMessage}
      </span>
    );
  }
  return (
    <span className="field-help">
      {hasChanges && nextRevision !== null ? copy.pendingHint(nextRevision) : copy.limitsHint}
    </span>
  );
}

/** Reference documents or scripts list and file controls inside the skill editor. */
export default function SkillFilesSection<M extends FileMeta>({
  copy,
  files,
  errors,
  archived,
  busy,
  nextRevision,
  currentRevision,
  onAddFiles,
  onReplaceFile,
  onRemove,
  onUndoRemove,
  onPreview,
}: SkillFilesSectionProps<M>) {
  const addInputRef = useRef<HTMLInputElement>(null);
  const replaceInputRef = useRef<HTMLInputElement>(null);
  const replacingKeyRef = useRef<string | null>(null);

  const { kind, idPrefix } = copy;
  const accept = kind.extensions.join(",");
  const activeCount = activeDraftFiles(files).length;
  const totalBytes = totalDraftBytes(files);
  const atCountLimit = activeCount >= kind.maxCount;
  const atSizeLimit = kind.maxTotalBytes !== null && totalBytes >= kind.maxTotalBytes;
  const atLimit = atCountLimit || atSizeLimit;
  const hasChanges = hasFileChanges(files);
  const headingId = `${idPrefix}-heading`;
  const limitReasonId = `${idPrefix}-limit-reason`;

  function openReplacePicker(key: string) {
    replacingKeyRef.current = key;
    if (replaceInputRef.current) {
      replaceInputRef.current.value = "";
      replaceInputRef.current.click();
    }
  }

  return (
    <section className="doc-section" aria-labelledby={headingId}>
      <div className="doc-section-head">
        <div className="doc-section-title">
          <h3 id={headingId} className="label">
            {copy.title}
          </h3>
          <span className={`doc-counter${atLimit ? " is-limit" : ""}`}>{copy.counter(activeCount, totalBytes)}</span>
        </div>
        {archived ? (
          <span className="muted xs">Read-only</span>
        ) : (
          <div className="doc-section-actions">
            <input
              ref={addInputRef}
              type="file"
              accept={accept}
              multiple
              className="visually-hidden"
              aria-label={`Add ${copy.pickerLabel} file`}
              onChange={(event) => {
                if (event.target.files && event.target.files.length > 0) {
                  onAddFiles(event.target.files);
                }
                event.target.value = "";
              }}
            />
            <input
              ref={replaceInputRef}
              type="file"
              accept={accept}
              className="visually-hidden"
              aria-label={`Replace ${copy.pickerLabel} file`}
              onChange={(event) => {
                const file = event.target.files?.[0];
                const key = replacingKeyRef.current;
                replacingKeyRef.current = null;
                if (file && key) onReplaceFile(key, file);
                event.target.value = "";
              }}
            />
            <button
              type="button"
              className="btn-sm doc-add-btn"
              disabled={busy || atCountLimit}
              aria-describedby={atCountLimit ? limitReasonId : undefined}
              onClick={() => addInputRef.current?.click()}
            >
              {Icon.plus(14)}
              <span>{copy.addButton}</span>
            </button>
          </div>
        )}
      </div>

      {copy.note && <span className="field-help">{copy.note}</span>}

      <SectionHint
        copy={copy}
        archived={archived}
        nextRevision={nextRevision}
        currentRevision={currentRevision}
        atCountLimit={atCountLimit}
        limitReasonId={limitReasonId}
        hasChanges={hasChanges}
      />

      {errors.length > 0 && (
        <div className="doc-errors" role="alert">
          {errors.map((message, index) => (
            <span key={`${index}-${message}`} className="field-error">
              {message}
            </span>
          ))}
        </div>
      )}

      {files.length > 0 && (
        <ul
          className={`doc-list${files.length > 5 ? " doc-list-scroll" : ""}`}
          aria-label={`${archived ? "Archived" : "Attached"} ${copy.listLabel}`}
        >
          {files.map((file) => {
            const name = fileName(file);
            return (
              <li key={file.key} className={rowClassName(file, archived)}>
                <button
                  type="button"
                  className="doc-row-main"
                  aria-label={`Preview ${name}`}
                  onClick={() => onPreview(file)}
                >
                  <span className="doc-icon" aria-hidden="true">
                    {Icon.file(15)}
                  </span>
                  <span className="doc-name cut grow">{name}</span>
                  {!archived && file.status === "new" && <span className="doc-badge is-new">New</span>}
                  {!archived && file.status === "replaced" && (
                    <span className="doc-badge is-replaced">Replaced</span>
                  )}
                  {!archived && file.status === "removed" && (
                    <span className="doc-badge is-removed">Removed</span>
                  )}
                  <span className="doc-type">{kind.typeLabel(name)}</span>
                  <span className="doc-size">{formatFileSize(fileSizeBytes(file))}</span>
                </button>
                {!archived && (
                  <div className="doc-row-actions">
                    {file.status === "removed" ? (
                      <button
                        type="button"
                        className="btn-sm"
                        disabled={busy}
                        aria-label={`Undo removing ${name}`}
                        onClick={() => onUndoRemove(file.key)}
                      >
                        Undo
                      </button>
                    ) : (
                      <>
                        <button
                          type="button"
                          className="btn-sm"
                          disabled={busy}
                          aria-label={`Replace ${name}`}
                          onClick={() => openReplacePicker(file.key)}
                        >
                          Replace
                        </button>
                        <button
                          type="button"
                          className="btn-sm is-danger"
                          disabled={busy}
                          aria-label={`Remove ${name}`}
                          onClick={() => onRemove(file.key)}
                        >
                          Remove
                        </button>
                      </>
                    )}
                  </div>
                )}
              </li>
            );
          })}
        </ul>
      )}
    </section>
  );
}
