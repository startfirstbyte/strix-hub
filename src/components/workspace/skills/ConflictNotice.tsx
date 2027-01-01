import type { SkillDetail } from "../../../lib/api";

/** Says a save collided with a newer revision, and offers to load it or to copy the draft. */
export default function ConflictNotice({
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
