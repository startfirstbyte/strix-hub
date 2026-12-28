import { Icon } from "../../../lib/icons";
import { formatBytes, MAX_ATTACHMENT_BYTES, type PendingFile } from "./useAttachments";

export default function AttachmentStrip({
  pending,
  sending,
  onRetry,
  onRemove,
}: {
  pending: readonly PendingFile[];
  sending: boolean;
  onRetry: (localId: string) => void;
  onRemove: (localId: string) => void;
}) {
  if (pending.length === 0) return null;

  return (
    <div className="attach-strip" aria-label="Pending attachments">
      {pending.map((p) => (
        <div
          key={p.localId}
          className={`attach-chip ${p.previewUrl ? "has-img" : ""} ${p.status === "error" ? "is-err" : ""} ${"path" in p.source ? "linked-file" : ""}`}
        >
          {p.previewUrl ? (
            <img className="attach-thumb" src={p.previewUrl} alt={p.name} />
          ) : (
            <span className="attach-ic">{Icon.file(16)}</span>
          )}
          <div className="attach-info">
            <span className="attach-name" title={p.name}>
              {p.name}
            </span>
            <span className="attach-sub">
              {p.status === "uploading" && ("path" in p.source ? "Linking…" : "Uploading…")}
              {p.status === "waiting" && formatBytes(p.bytes)}
              {p.status === "ready" && (p.attachment.linked ? "Project file · linked" : formatBytes(p.bytes))}
              {p.status === "error" && (
                <span className="err" title={p.error}>
                  {p.error}
                </span>
              )}
            </span>
          </div>
          {p.status === "error" && p.bytes <= MAX_ATTACHMENT_BYTES && (
            <button
              type="button"
              className="attach-act"
              aria-label={`Retry ${p.name}`}
              title="Retry"
              onClick={() => onRetry(p.localId)}
            >
              {Icon.refresh(14)}
            </button>
          )}
          <button
            type="button"
            className="attach-act"
            aria-label={`Remove ${p.name}`}
            title="Remove"
            disabled={sending && (p.status === "ready" || p.status === "waiting")}
            onClick={() => onRemove(p.localId)}
          >
            {Icon.x(14)}
          </button>
        </div>
      ))}
    </div>
  );
}
