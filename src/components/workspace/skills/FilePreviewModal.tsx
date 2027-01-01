import { useEffect } from "react";
import { formatFileSize } from "./draftFiles";

export interface FilePreviewModalProps {
  /** What the file is, used in the loading and error text. */
  noun: "document" | "script";
  name: string;
  /** Short type shown next to the size, such as ".md" or "python". */
  typeLabel: string;
  revisionLabel: string;
  skillName: string;
  sizeBytes: number;
  content: string | null;
  loading: boolean;
  error: string | null;
  onRetry?: () => void;
  onClose: () => void;
}

type PreviewBodyProps = Pick<FilePreviewModalProps, "noun" | "content" | "loading" | "error" | "onRetry">;

/** The file's content, or why it is not on screen yet. */
function PreviewBody({ noun, content, loading, error, onRetry }: PreviewBodyProps) {
  if (loading) return <p className="muted small">Loading {noun}…</p>;
  if (error) {
    return (
      <div role="alert">
        <p className="small err">Could not load {noun}: {error}</p>
        {onRetry && (
          <button type="button" className="btn-sm" onClick={onRetry}>
            Retry
          </button>
        )}
      </div>
    );
  }
  return <pre className="doc-preview-code">{content ?? ""}</pre>;
}

/** Read-only overlay for inspecting a saved, archived, or draft skill reference document or script. */
export default function FilePreviewModal({
  noun,
  name,
  typeLabel,
  revisionLabel,
  skillName,
  sizeBytes,
  content,
  loading,
  error,
  onRetry,
  onClose,
}: FilePreviewModalProps) {
  useEffect(() => {
    function handleKeyDown(event: KeyboardEvent) {
      if (event.key === "Escape") onClose();
    }
    window.addEventListener("keydown", handleKeyDown);
    return () => window.removeEventListener("keydown", handleKeyDown);
  }, [onClose]);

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
              {typeLabel} · {formatFileSize(sizeBytes)}
            </span>
          </div>
          <button type="button" className="btn-sm" onClick={onClose}>
            Close
          </button>
        </div>

        <div className="doc-preview-body">
          <PreviewBody noun={noun} content={content} loading={loading} error={error} onRetry={onRetry} />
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
