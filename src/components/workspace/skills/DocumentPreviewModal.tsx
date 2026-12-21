import { useEffect } from "react";
import { extensionOf, formatDocSize } from "./documents";

export interface DocumentPreviewModalProps {
  name: string;
  revisionLabel: string;
  skillName: string;
  sizeBytes: number;
  content: string | null;
  loading: boolean;
  error: string | null;
  onRetry?: () => void;
  onClose: () => void;
}

/** Read-only overlay for inspecting a saved, archived, or draft skill reference document. */
export default function DocumentPreviewModal({
  name,
  revisionLabel,
  skillName,
  sizeBytes,
  content,
  loading,
  error,
  onRetry,
  onClose,
}: DocumentPreviewModalProps) {
  useEffect(() => {
    function handleKeyDown(event: KeyboardEvent) {
      if (event.key === "Escape") onClose();
    }
    window.addEventListener("keydown", handleKeyDown);
    return () => window.removeEventListener("keydown", handleKeyDown);
  }, [onClose]);

  const ext = extensionOf(name) || "text";

  return (
    <div className="scrim" onClick={onClose}>
      <div
        className="doc-preview"
        role="dialog"
        aria-modal="true"
        aria-label={`Preview ${name}`}
        onClick={(event) => event.stopPropagation()}
      >
        <div className="doc-preview-head">
          <div className="doc-preview-title">
            <span className="doc-preview-name">{name}</span>
            <span className="doc-preview-pill">{revisionLabel}</span>
            <span className="doc-preview-meta">
              {ext} · {formatDocSize(sizeBytes)}
            </span>
          </div>
          <button type="button" className="btn-sm" onClick={onClose}>
            Close
          </button>
        </div>

        <div className="doc-preview-body">
          {loading ? (
            <p className="muted small">Loading document…</p>
          ) : error ? (
            <div role="alert">
              <p className="small err">Could not load document: {error}</p>
              {onRetry && (
                <button type="button" className="btn-sm" onClick={onRetry}>
                  Retry
                </button>
              )}
            </div>
          ) : (
            <pre className="doc-preview-code">{content ?? ""}</pre>
          )}
        </div>

        <div className="doc-preview-foot">
          <span>Read-only preview</span>
          <span>
            {skillName} · {revisionLabel}
          </span>
        </div>
      </div>
    </div>
  );
}
