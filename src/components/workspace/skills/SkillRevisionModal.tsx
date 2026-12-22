import { useEffect, useRef, useState } from "react";
import { useQuery } from "@tanstack/react-query";
import type { MessageSkill } from "../../../lib/api";
import { Icon } from "../../../lib/icons";
import { useStickyError } from "../../../stores/hubQueries";
import { skillRevisionOptions } from "../../../stores/libraryQueries";
import { DOCUMENT_KIND, formatFileSize, SCRIPT_KIND, type FileKind, type FileMeta } from "./draftFiles";
import FilePreviewModal from "./FilePreviewModal";

interface RevisionFilePreview {
  kind: FileKind;
  file: FileMeta;
  content: string | null;
  loading: boolean;
  error: string | null;
}

/** Read-only list of the files one revision kept; a click opens a preview. */
function RevisionFilesSection({
  kind,
  title,
  ariaLabel,
  files,
  delivered,
  onOpen,
}: {
  kind: FileKind;
  title: string;
  ariaLabel: string;
  files: readonly FileMeta[];
  /** Names of the files the reply received; null when the reply did not track them. */
  delivered: ReadonlySet<string> | null;
  onOpen: (kind: FileKind, file: FileMeta) => void;
}) {
  return (
    <section className="doc-section" aria-label={ariaLabel}>
      <div className="doc-section-head">
        <div className="doc-section-title">
          <h3 className="label">{title}</h3>
          <span className="doc-counter">
            {files.length} {files.length === 1 ? kind.noun : `${kind.noun}s`}
          </span>
        </div>
        <span className="muted xs">Read-only</span>
      </div>
      {files.length === 0 ? (
        <span className="field-help">This revision has no {title.toLowerCase()}.</span>
      ) : (
        <ul className="doc-list">
          {files.map((file) => (
            <li key={file.id} className="doc-row is-readonly">
              <button
                type="button"
                className="doc-row-main"
                aria-label={`Preview ${file.name}`}
                onClick={() => onOpen(kind, file)}
              >
                <span className="doc-icon" aria-hidden="true">
                  {Icon.file(15)}
                </span>
                <span className="doc-name cut grow">{file.name}</span>
                {delivered?.has(file.name) && <span className="doc-badge is-new">Delivered</span>}
                <span className="doc-type">{kind.typeLabel(file.name)}</span>
                <span className="doc-size">{formatFileSize(file.size_bytes)}</span>
              </button>
            </li>
          ))}
        </ul>
      )}
    </section>
  );
}

/** Read-only viewer for the exact skill revision and documents a reply used. */
export default function SkillRevisionModal({
  skill,
  onClose,
}: {
  skill: MessageSkill;
  onClose: () => void;
}) {
  const opts = skillRevisionOptions(skill.skill_id, skill.revision);
  const query = useQuery(opts);
  const loadError = useStickyError(opts.queryKey, query.error, query.data !== undefined);
  const [preview, setPreview] = useState<RevisionFilePreview | null>(null);
  const previewReqRef = useRef(0);
  const aliveRef = useRef(true);
  /** Loaded contents by kind and file id, since a document and a script can share an id. */
  const cacheRef = useRef<Map<string, string>>(new Map());

  useEffect(() => {
    aliveRef.current = true;
    return () => {
      aliveRef.current = false;
    };
  }, []);

  useEffect(() => {
    if (preview) return;
    function handleKeyDown(event: KeyboardEvent) {
      if (event.key === "Escape") onClose();
    }
    window.addEventListener("keydown", handleKeyDown);
    return () => window.removeEventListener("keydown", handleKeyDown);
  }, [onClose, preview]);

  function openFile(kind: FileKind, file: FileMeta) {
    const cacheKey = `${kind.noun}-${file.id}`;
    const cached = cacheRef.current.get(cacheKey);
    if (cached !== undefined) {
      setPreview({ kind, file, content: cached, loading: false, error: null });
      return;
    }
    const reqId = ++previewReqRef.current;
    setPreview({ kind, file, content: null, loading: true, error: null });
    void kind
      .load(skill.skill_id, skill.revision, file.id)
      .then((loaded) => {
        cacheRef.current.set(cacheKey, loaded.content);
        if (!aliveRef.current || previewReqRef.current !== reqId) return;
        setPreview({ kind, file, content: loaded.content, loading: false, error: null });
      })
      .catch((error: unknown) => {
        if (!aliveRef.current || previewReqRef.current !== reqId) return;
        setPreview({ kind, file, content: null, loading: false, error: String(error) });
      });
  }

  const deliveredDocuments = new Set(skill.documents ?? []);
  const detail = query.data;
  const loading = query.isPending && !loadError;
  const failed = loadError !== null && detail === undefined;
  const displayName = detail?.name ?? skill.name;

  return (
    <>
      <div className="scrim" onClick={onClose}>
        <div
          className="doc-preview"
          role="dialog"
          aria-modal="true"
          aria-label={`Skill ${displayName} Revision ${skill.revision}`}
          onClick={(event) => event.stopPropagation()}
        >
          <div className="doc-preview-head">
            <div className="doc-preview-title">
              <span className="doc-preview-name">{displayName}</span>
              <span className="doc-preview-pill">Revision {skill.revision}</span>
              {detail?.archived && <span className="doc-preview-pill">Archived</span>}
              {detail?.proposed_by && (
                <span className="doc-preview-pill">Proposed by {detail.proposed_by}</span>
              )}
            </div>
            <button type="button" className="btn-sm" onClick={onClose}>
              Close
            </button>
          </div>

          <div className="doc-preview-body">
            {loading && <p className="muted small">Loading skill revision…</p>}
            {failed && (
              <div role="alert">
                <p className="small err">Could not load skill revision: {loadError}</p>
                <button type="button" className="btn-sm" onClick={() => void query.refetch()}>
                  Retry
                </button>
              </div>
            )}
            {detail && (
              <>
                {detail.description && (
                  <div className="field-group">
                    <span className="label">When to use</span>
                    <p className="small">{detail.description}</p>
                  </div>
                )}

                <div className="field-group">
                  <span className="label">Instructions (Markdown)</span>
                  <pre className="doc-preview-code">{detail.instructions}</pre>
                </div>

                <RevisionFilesSection
                  kind={DOCUMENT_KIND}
                  title="Reference documents"
                  ariaLabel="Revision reference documents"
                  files={detail.documents}
                  delivered={deliveredDocuments}
                  onOpen={openFile}
                />

                <RevisionFilesSection
                  kind={SCRIPT_KIND}
                  title="Scripts"
                  ariaLabel="Revision scripts"
                  files={detail.scripts}
                  delivered={null}
                  onOpen={openFile}
                />
              </>
            )}
          </div>

          <div className="doc-preview-foot">
            <span>Read-only revision snapshot</span>
            <span>
              {displayName} · Revision {skill.revision}
            </span>
          </div>
        </div>
      </div>

      {preview && (
        <FilePreviewModal
          noun={preview.kind.noun}
          name={preview.file.name}
          typeLabel={preview.kind.typeLabel(preview.file.name)}
          revisionLabel={`Revision ${skill.revision}`}
          skillName={displayName}
          sizeBytes={preview.file.size_bytes}
          content={preview.content}
          loading={preview.loading}
          error={preview.error}
          onRetry={() => openFile(preview.kind, preview.file)}
          onClose={() => {
            previewReqRef.current += 1;
            setPreview(null);
          }}
        />
      )}
    </>
  );
}
