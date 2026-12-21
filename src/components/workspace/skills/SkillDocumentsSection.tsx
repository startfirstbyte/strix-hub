import { useRef } from "react";
import {
  SKILL_DOCUMENT_EXTENSIONS,
  SKILL_REVISION_DOCUMENTS_MAX,
  SKILL_REVISION_DOCUMENTS_MAX_BYTES,
} from "../../../lib/api";
import { Icon } from "../../../lib/icons";
import {
  activeDraftDocuments,
  documentName,
  documentSizeBytes,
  extensionOf,
  formatDocSize,
  totalDraftBytes,
  type DraftDocument,
} from "./documents";

export interface SkillDocumentsSectionProps {
  documents: readonly DraftDocument[];
  errors: readonly string[];
  archived: boolean;
  busy: boolean;
  nextRevision: number | null;
  currentRevision: number | null;
  onAddFiles: (files: FileList) => void;
  onReplaceFile: (key: string, file: File) => void;
  onRemove: (key: string) => void;
  onUndoRemove: (key: string) => void;
  onPreview: (doc: DraftDocument) => void;
}

const ACCEPT_EXTENSIONS = SKILL_DOCUMENT_EXTENSIONS.join(",");

/** Reference documents list and file controls inside the skill editor. */
export default function SkillDocumentsSection({
  documents,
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
}: SkillDocumentsSectionProps) {
  const addInputRef = useRef<HTMLInputElement>(null);
  const replaceInputRef = useRef<HTMLInputElement>(null);
  const replacingKeyRef = useRef<string | null>(null);

  const activeCount = activeDraftDocuments(documents).length;
  const totalBytes = totalDraftBytes(documents);
  const atCountLimit = activeCount >= SKILL_REVISION_DOCUMENTS_MAX;
  const atSizeLimit = totalBytes >= SKILL_REVISION_DOCUMENTS_MAX_BYTES;
  const atLimit = atCountLimit || atSizeLimit;
  const hasChanges = documents.some((doc) => doc.status !== "saved");

  function openReplacePicker(key: string) {
    replacingKeyRef.current = key;
    if (replaceInputRef.current) {
      replaceInputRef.current.value = "";
      replaceInputRef.current.click();
    }
  }

  return (
    <section className="doc-section" aria-labelledby="docs-heading">
      <div className="doc-section-head">
        <div className="doc-section-title">
          <h3 id="docs-heading" className="label">
            Reference documents
          </h3>
          <span className={`doc-counter${atLimit ? " is-limit" : ""}`}>
            {activeCount} of {SKILL_REVISION_DOCUMENTS_MAX} · {formatDocSize(totalBytes)} of{" "}
            {formatDocSize(SKILL_REVISION_DOCUMENTS_MAX_BYTES)}
          </span>
        </div>
        {archived ? (
          <span className="muted xs">Read-only</span>
        ) : (
          <div className="doc-section-actions">
            <input
              ref={addInputRef}
              type="file"
              accept={ACCEPT_EXTENSIONS}
              multiple
              className="visually-hidden"
              aria-label="Add reference document file"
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
              accept={ACCEPT_EXTENSIONS}
              className="visually-hidden"
              aria-label="Replace reference document file"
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
              aria-describedby={atCountLimit ? "doc-limit-reason" : undefined}
              onClick={() => addInputRef.current?.click()}
            >
              {Icon.plus(14)}
              <span>Add document</span>
            </button>
          </div>
        )}
      </div>

      {archived ? (
        <span className="field-help">
          Documents kept on Revision {currentRevision ?? 1}. Select a file to preview its content.
        </span>
      ) : atCountLimit ? (
        <span id="doc-limit-reason" className="doc-limit-hint">
          This revision has {SKILL_REVISION_DOCUMENTS_MAX} documents. Remove one to add another.
        </span>
      ) : (
        <span className="field-help">
          {hasChanges && nextRevision !== null
            ? `Agents get these files when they load this skill. Document changes take effect when you save revision ${nextRevision}.`
            : "Agents get these files when they load this skill. Supported: .md, .txt, .csv, .json · up to 64 KB each."}
        </span>
      )}

      {errors.length > 0 && (
        <div className="doc-errors" role="alert">
          {errors.map((message, index) => (
            <span key={`${index}-${message}`} className="field-error">
              {message}
            </span>
          ))}
        </div>
      )}

      {documents.length > 0 && (
        <ul
          className={`doc-list${documents.length > 5 ? " doc-list-scroll" : ""}`}
          aria-label={archived ? "Archived reference documents" : "Attached reference documents"}
        >
          {documents.map((doc) => {
            const name = documentName(doc);
            const size = documentSizeBytes(doc);
            const ext = extensionOf(name) || "text";
            const rowClass = archived
              ? "doc-row is-readonly"
              : doc.status === "new"
                ? "doc-row is-new"
                : doc.status === "replaced"
                  ? "doc-row is-replaced"
                  : doc.status === "removed"
                    ? "doc-row is-removed"
                    : "doc-row";
            return (
              <li key={doc.key} className={rowClass}>
                <button
                  type="button"
                  className="doc-row-main"
                  aria-label={`Preview ${name}`}
                  onClick={() => onPreview(doc)}
                >
                  <span className="doc-icon" aria-hidden="true">
                    {Icon.file(15)}
                  </span>
                  <span className="doc-name cut grow">{name}</span>
                  {!archived && doc.status === "new" && <span className="doc-badge is-new">New</span>}
                  {!archived && doc.status === "replaced" && (
                    <span className="doc-badge is-replaced">Replaced</span>
                  )}
                  {!archived && doc.status === "removed" && (
                    <span className="doc-badge is-removed">Removed</span>
                  )}
                  <span className="doc-type">{ext}</span>
                  <span className="doc-size">{formatDocSize(size)}</span>
                </button>
                {!archived && (
                  <div className="doc-row-actions">
                    {doc.status === "removed" ? (
                      <button
                        type="button"
                        className="btn-sm"
                        disabled={busy}
                        aria-label={`Undo removing ${name}`}
                        onClick={() => onUndoRemove(doc.key)}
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
                          onClick={() => openReplacePicker(doc.key)}
                        >
                          Replace
                        </button>
                        <button
                          type="button"
                          className="btn-sm is-danger"
                          disabled={busy}
                          aria-label={`Remove ${name}`}
                          onClick={() => onRemove(doc.key)}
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
