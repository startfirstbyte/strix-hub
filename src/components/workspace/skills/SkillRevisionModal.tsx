import { useEffect, useRef, useState } from "react";
import { useQuery } from "@tanstack/react-query";
import { hub, type MessageSkill, type SkillDocumentMeta } from "../../../lib/api";
import { Icon } from "../../../lib/icons";
import { useStickyError } from "../../../stores/hubQueries";
import { skillRevisionOptions } from "../../../stores/libraryQueries";
import DocumentPreviewModal from "./DocumentPreviewModal";
import { extensionOf, formatDocSize } from "./documents";

interface RevisionDocPreview {
  doc: SkillDocumentMeta;
  content: string | null;
  loading: boolean;
  error: string | null;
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
  const [preview, setPreview] = useState<RevisionDocPreview | null>(null);
  const previewReqRef = useRef(0);
  const aliveRef = useRef(true);
  const cacheRef = useRef<Map<number, string>>(new Map());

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

  function openDocument(doc: SkillDocumentMeta) {
    const cached = cacheRef.current.get(doc.id);
    if (cached !== undefined) {
      setPreview({ doc, content: cached, loading: false, error: null });
      return;
    }
    const reqId = ++previewReqRef.current;
    setPreview({ doc, content: null, loading: true, error: null });
    void hub
      .skillDocument(skill.skill_id, skill.revision, doc.id)
      .then((loaded) => {
        cacheRef.current.set(doc.id, loaded.content);
        if (!aliveRef.current || previewReqRef.current !== reqId) return;
        setPreview({ doc, content: loaded.content, loading: false, error: null });
      })
      .catch((error: unknown) => {
        if (!aliveRef.current || previewReqRef.current !== reqId) return;
        setPreview({ doc, content: null, loading: false, error: String(error) });
      });
  }

  const deliveredSet = new Set(skill.documents ?? []);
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

                <section className="doc-section" aria-label="Revision reference documents">
                  <div className="doc-section-head">
                    <div className="doc-section-title">
                      <h3 className="label">Reference documents</h3>
                      <span className="doc-counter">
                        {detail.documents.length}{" "}
                        {detail.documents.length === 1 ? "document" : "documents"}
                      </span>
                    </div>
                    <span className="muted xs">Read-only</span>
                  </div>
                  {detail.documents.length === 0 ? (
                    <span className="field-help">This revision has no reference documents.</span>
                  ) : (
                    <ul className="doc-list">
                      {detail.documents.map((doc) => {
                        const delivered = deliveredSet.has(doc.name);
                        const ext = extensionOf(doc.name) || "text";
                        return (
                          <li key={doc.id} className="doc-row is-readonly">
                            <button
                              type="button"
                              className="doc-row-main"
                              aria-label={`Preview ${doc.name}`}
                              onClick={() => openDocument(doc)}
                            >
                              <span className="doc-icon" aria-hidden="true">
                                {Icon.file(15)}
                              </span>
                              <span className="doc-name cut grow">{doc.name}</span>
                              {delivered && <span className="doc-badge is-new">Delivered</span>}
                              <span className="doc-type">{ext}</span>
                              <span className="doc-size">{formatDocSize(doc.size_bytes)}</span>
                            </button>
                          </li>
                        );
                      })}
                    </ul>
                  )}
                </section>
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
        <DocumentPreviewModal
          name={preview.doc.name}
          revisionLabel={`Revision ${skill.revision}`}
          skillName={displayName}
          sizeBytes={preview.doc.size_bytes}
          content={preview.content}
          loading={preview.loading}
          error={preview.error}
          onRetry={() => openDocument(preview.doc)}
          onClose={() => {
            previewReqRef.current += 1;
            setPreview(null);
          }}
        />
      )}
    </>
  );
}
