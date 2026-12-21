import { useEffect, useRef, useState } from "react";
import {
  hub,
  SKILL_DESCRIPTION_MAX_CHARS,
  SKILL_INSTRUCTIONS_MAX_BYTES,
  SKILL_NAME_MAX_CHARS,
  type SaveOutcome,
  type SkillDetail,
  type SkillDocumentInput,
  type SkillFieldErrors,
  type SkillSummary,
} from "../../../lib/api";
import DocumentPreviewModal from "./DocumentPreviewModal";
import {
  activeDraftDocuments,
  documentName,
  documentSizeBytes,
  hasDocumentChanges,
  initDraftDocuments,
  readSelectedFile,
  validateCandidateDocument,
  validateRestoreDocument,
  type DraftDocument,
} from "./documents";
import { countTrimmedChars, countUtf8Bytes, formatByteCount, formatSkillDateTime } from "./format";
import SkillDocumentsSection from "./SkillDocumentsSection";
import SkillSwitch, { needsDescription, NEEDS_DESCRIPTION_HINT } from "./SkillSwitch";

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

const SWITCH_HINT_ID = "skill-switch-hint";

interface PreviewState {
  doc: DraftDocument;
  content: string | null;
  loading: boolean;
  error: string | null;
}

function ConflictNotice({
  serverSkill,
  hasDocDraftChanges,
  copied,
  busy,
  onLoadLatest,
  onCopyDraft,
}: {
  serverSkill: SkillDetail;
  hasDocDraftChanges: boolean;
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
          {hasDocDraftChanges
            ? " Load latest will discard your unsaved text and draft document changes."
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
  const [base, setBase] = useState<SkillDetail | null>(skill);
  const [name, setName] = useState(skill?.name ?? "");
  const [description, setDescription] = useState(skill?.description ?? "");
  const [instructions, setInstructions] = useState(skill?.instructions ?? "");
  const [documents, setDocuments] = useState<DraftDocument[]>(() => initDraftDocuments(skill?.documents));
  const [docErrors, setDocErrors] = useState<string[]>([]);
  const [preview, setPreview] = useState<PreviewState | null>(null);
  const [fieldErrors, setFieldErrors] = useState<SkillFieldErrors>({});
  const [conflict, setConflict] = useState<SkillDetail | null>(null);
  const [copiedDraft, setCopiedDraft] = useState(false);
  const [actionError, setActionError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  /** Files picked with Add or Replace whose bytes are still being read. Save waits for them. */
  const [readingFiles, setReadingFiles] = useState(0);
  const writingRef = useRef(false);
  const aliveRef = useRef(true);
  const nextNewKeyRef = useRef(1);
  const previewReqRef = useRef(0);
  const draftEpochRef = useRef(0);
  /** The latest Replace request for each document key. Remove or a newer Replace drops older ones. */
  const replaceReqsRef = useRef<Map<string, number>>(new Map());
  const nextReplaceReqRef = useRef(1);
  const documentsRef = useRef<DraftDocument[]>(documents);
  const cachedContentsRef = useRef<Map<number, string>>(new Map());

  function replaceDocuments(next: DraftDocument[]) {
    documentsRef.current = next;
    setDocuments(next);
  }

  useEffect(() => {
    aliveRef.current = true;
    return () => {
      aliveRef.current = false;
    };
  }, []);

  const archived = base?.archived ?? false;
  const isNew = base === null;
  const docsDirty = hasDocumentChanges(documents);
  const dirty = isNew
    ? name.length > 0 || description.length > 0 || instructions.length > 0 || documents.length > 0
    : name.trim() !== base.name ||
      description.trim() !== base.description ||
      instructions !== base.instructions ||
      docsDirty;

  const nameChars = countTrimmedChars(name);
  const descriptionChars = countTrimmedChars(description);
  const instructionsBytes = countUtf8Bytes(instructions);
  const nameInvalid = Boolean(fieldErrors.name) || nameChars > SKILL_NAME_MAX_CHARS;
  const descriptionInvalid =
    Boolean(fieldErrors.description) || descriptionChars > SKILL_DESCRIPTION_MAX_CHARS;
  const instructionsInvalid =
    Boolean(fieldErrors.instructions) || instructionsBytes > SKILL_INSTRUCTIONS_MAX_BYTES;
  const canSave = !busy && !archived && conflict === null && readingFiles === 0 && (isNew || dirty);
  const canDiscard = !busy && !archived && (isNew || dirty || conflict !== null);
  const combinedDocErrors = [...docErrors, ...(fieldErrors.documents ?? [])];

  function clearDocFieldErrors() {
    setDocErrors([]);
    if (fieldErrors.documents) {
      setFieldErrors((prev) => ({ ...prev, documents: undefined }));
    }
  }

  function applyOutcome(outcome: SaveOutcome, wasNew: boolean) {
    switch (outcome.status) {
      case "saved":
        draftEpochRef.current += 1;
        cachedContentsRef.current.clear();
        setBase(outcome.skill);
        setName(outcome.skill.name);
        setDescription(outcome.skill.description);
        setInstructions(outcome.skill.instructions);
        replaceDocuments(initDraftDocuments(outcome.skill.documents));
        setDocErrors([]);
        setPreview(null);
        setFieldErrors({});
        setConflict(null);
        setCopiedDraft(false);
        setActionError(null);
        onSaved(outcome.skill, wasNew);
        return;
      case "invalid":
        setFieldErrors(outcome.fields);
        setActionError(null);
        return;
      case "conflict":
        setConflict(outcome.skill);
        setFieldErrors({});
        setCopiedDraft(false);
        setActionError(null);
        return;
      default: {
        const unreachable: never = outcome;
        return unreachable;
      }
    }
  }

  async function runAction(work: () => Promise<void>) {
    if (writingRef.current) return;
    writingRef.current = true;
    setBusy(true);
    setActionError(null);
    try {
      await work();
    } catch (error) {
      if (aliveRef.current) setActionError(String(error));
    } finally {
      writingRef.current = false;
      if (aliveRef.current) setBusy(false);
    }
  }

  async function resolveDocumentInputs(
    current: SkillDetail | null,
    draftDocs: readonly DraftDocument[],
  ): Promise<SkillDocumentInput[]> {
    const active = activeDraftDocuments(draftDocs);
    return Promise.all(
      active.map(async (doc) => {
        if (doc.status === "new" || doc.status === "replaced") {
          return { name: doc.name, content: doc.content };
        }
        const cached = cachedContentsRef.current.get(doc.meta.id);
        if (cached !== undefined) {
          return { name: doc.meta.name, content: cached };
        }
        if (!current) {
          throw new Error(`Could not read ${doc.meta.name}: missing saved revision.`);
        }
        const loaded = await hub.skillDocument(current.id, current.revision, doc.meta.id);
        cachedContentsRef.current.set(doc.meta.id, loaded.content);
        return { name: doc.meta.name, content: loaded.content };
      }),
    );
  }

  function submitSave() {
    if (!canSave) return;
    const current = base;
    const snapshotDocs = documents;
    void runAction(async () => {
      const resolvedDocs = await resolveDocumentInputs(current, snapshotDocs);
      if (!aliveRef.current) return;
      const draft = { name, description, instructions, documents: resolvedDocs };
      const outcome = current
        ? await hub.editSkill(current.id, draft, current.revision_id)
        : await hub.createSkill(draft);
      if (!aliveRef.current) return;
      applyOutcome(outcome, current === null);
    });
  }

  /** Read picked files while Save stays disabled, so a save never misses a file still being read. */
  async function readPickedFiles(files: readonly File[]) {
    setReadingFiles((count) => count + files.length);
    try {
      return await Promise.all(files.map((file) => readSelectedFile(file)));
    } finally {
      if (aliveRef.current) setReadingFiles((count) => count - files.length);
    }
  }

  function handleAddFiles(files: FileList) {
    const picked = Array.from(files);
    if (picked.length === 0 || archived) return;
    const epoch = draftEpochRef.current;
    void (async () => {
      const readResults = await readPickedFiles(picked);
      if (!aliveRef.current || draftEpochRef.current !== epoch) return;
      const errors: string[] = [];
      const baseline = documentsRef.current;
      let nextDocs = baseline;
      for (const result of readResults) {
        if (!result.ok) {
          errors.push(result.error);
          continue;
        }
        const problem = validateCandidateDocument(result.name, result.content, nextDocs);
        if (problem) {
          errors.push(problem);
          continue;
        }
        const key = `new-${nextNewKeyRef.current++}`;
        nextDocs = [
          ...nextDocs,
          {
            status: "new",
            key,
            name: result.name,
            content: result.content,
            sizeBytes: result.sizeBytes,
          },
        ];
      }
      if (nextDocs !== baseline) {
        if (base && !archived) onEditStart(base.id);
        replaceDocuments(nextDocs);
      }
      setDocErrors(errors);
      if (fieldErrors.documents) {
        setFieldErrors((prev) => ({ ...prev, documents: undefined }));
      }
    })();
  }

  function handleReplaceFile(key: string, file: File) {
    if (archived) return;
    const epoch = draftEpochRef.current;
    const request = nextReplaceReqRef.current++;
    replaceReqsRef.current.set(key, request);
    void (async () => {
      const [result] = await readPickedFiles([file]);
      if (!aliveRef.current || draftEpochRef.current !== epoch) return;
      // Remove, or a newer Replace of the same document, makes this read stale.
      if (replaceReqsRef.current.get(key) !== request) return;
      replaceReqsRef.current.delete(key);
      if (!result.ok) {
        setDocErrors([result.error]);
        return;
      }
      const currentDocs = documentsRef.current;
      if (!currentDocs.some((doc) => doc.key === key && doc.status !== "removed")) return;
      const problem = validateCandidateDocument(result.name, result.content, currentDocs, key);
      if (problem) {
        setDocErrors([problem]);
        return;
      }
      if (base && !archived) onEditStart(base.id);
      replaceDocuments(
        currentDocs.map((doc) => {
          if (doc.key !== key) return doc;
          if (doc.status === "new") {
            return {
              status: "new",
              key: doc.key,
              name: result.name,
              content: result.content,
              sizeBytes: result.sizeBytes,
            };
          }
          return {
            status: "replaced",
            key: doc.key,
            meta: doc.meta,
            name: result.name,
            content: result.content,
            sizeBytes: result.sizeBytes,
          };
        }),
      );
      clearDocFieldErrors();
    })();
  }

  function handleRemoveDocument(key: string) {
    if (archived) return;
    if (base && !archived) onEditStart(base.id);
    replaceReqsRef.current.delete(key);
    replaceDocuments(
      documentsRef.current.flatMap((doc) => {
        if (doc.key !== key) return [doc];
        if (doc.status === "new") return [];
        return [{ status: "removed", key: doc.key, meta: doc.meta }];
      }),
    );
    clearDocFieldErrors();
  }

  function handleUndoRemove(key: string) {
    if (archived) return;
    const currentDocs = documentsRef.current;
    const target = currentDocs.find((doc) => doc.key === key && doc.status === "removed");
    if (!target || target.status !== "removed") return;
    const problem = validateRestoreDocument(target.meta, currentDocs);
    if (problem) {
      setDocErrors([problem]);
      return;
    }
    replaceDocuments(
      currentDocs.map((doc) =>
        doc.key === key && doc.status === "removed"
          ? { status: "saved", key: doc.key, meta: doc.meta }
          : doc,
      ),
    );
    clearDocFieldErrors();
  }

  function openPreview(doc: DraftDocument) {
    if (doc.status === "new" || doc.status === "replaced") {
      setPreview({ doc, content: doc.content, loading: false, error: null });
      return;
    }
    const cached = cachedContentsRef.current.get(doc.meta.id);
    if (cached !== undefined) {
      setPreview({ doc, content: cached, loading: false, error: null });
      return;
    }
    if (!base) return;
    const requestId = ++previewReqRef.current;
    const skillId = base.id;
    const revision = base.revision;
    const docId = doc.meta.id;
    setPreview({ doc, content: null, loading: true, error: null });
    void hub
      .skillDocument(skillId, revision, docId)
      .then((loaded) => {
        cachedContentsRef.current.set(docId, loaded.content);
        if (!aliveRef.current || previewReqRef.current !== requestId) return;
        setPreview({ doc, content: loaded.content, loading: false, error: null });
      })
      .catch((error: unknown) => {
        if (!aliveRef.current || previewReqRef.current !== requestId) return;
        setPreview({ doc, content: null, loading: false, error: String(error) });
      });
  }

  function discardChanges() {
    if (!canDiscard) return;
    if (base === null) {
      draftEpochRef.current += 1;
      onDiscardNew();
      return;
    }
    const target = conflict ?? base;
    draftEpochRef.current += 1;
    cachedContentsRef.current.clear();
    setBase(target);
    setName(target.name);
    setDescription(target.description);
    setInstructions(target.instructions);
    replaceDocuments(initDraftDocuments(target.documents));
    setDocErrors([]);
    setPreview(null);
    setFieldErrors({});
    setConflict(null);
    setCopiedDraft(false);
    setActionError(null);
    if (conflict) onLoadLatest(conflict);
  }

  function loadLatest() {
    if (!conflict) return;
    const latest = conflict;
    draftEpochRef.current += 1;
    cachedContentsRef.current.clear();
    setBase(latest);
    setName(latest.name);
    setDescription(latest.description);
    setInstructions(latest.instructions);
    replaceDocuments(initDraftDocuments(latest.documents));
    setDocErrors([]);
    setPreview(null);
    setFieldErrors({});
    setConflict(null);
    setCopiedDraft(false);
    setActionError(null);
    onLoadLatest(latest);
  }

  function copyMyDraft() {
    const payload = [name.trim(), description.trim(), instructions]
      .filter((part) => part.length > 0)
      .join("\n\n");
    const clipboard = globalThis.navigator?.clipboard;
    if (!clipboard?.writeText) {
      setActionError("Clipboard is unavailable in this window.");
      return;
    }
    void clipboard.writeText(payload).then(
      () => {
        if (aliveRef.current) {
          setCopiedDraft(true);
          setActionError(null);
        }
      },
      (error: unknown) => {
        if (aliveRef.current) setActionError(`Could not copy draft: ${String(error)}`);
      },
    );
  }

  function archive() {
    if (!base || base.archived) return;
    const id = base.id;
    void runAction(async () => {
      const summary = await hub.archiveSkill(id);
      if (aliveRef.current) onArchived(summary);
    });
  }

  function restore() {
    if (!base || !base.archived) return;
    const id = base.id;
    void runAction(async () => {
      const summary = await hub.restoreSkill(id);
      if (aliveRef.current) onRestored(summary);
    });
  }

  const switchNeedsDescription =
    base !== null && !archived && needsDescription({ description: base.description, enabled });
  const descriptionDescribedBy = [
    "skill-description-help",
    fieldErrors.description ? "skill-description-err" : null,
    switchNeedsDescription ? SWITCH_HINT_ID : null,
  ]
    .filter(Boolean)
    .join(" ");

  const footerNote = conflict
    ? "Unsaved changes · Copy your draft if you need it, then load the latest revision to continue."
    : dirty
      ? "Unsaved changes"
      : isNew &&
          (fieldErrors.name ||
            fieldErrors.description ||
            fieldErrors.instructions ||
            combinedDocErrors.length > 0)
        ? "Fix the highlighted fields to save."
        : null;

  const previewRevisionLabel = preview
    ? preview.doc.status === "new" || preview.doc.status === "replaced"
      ? "Draft"
      : base
        ? `Revision ${base.revision}`
        : "Draft"
    : "";

  return (
    <>
      <header className="editor-head">
        <div className="editor-title">
          <h2>{base ? base.name : "New skill"}</h2>
          <span className="chip plain">{base ? `Revision ${base.revision}` : "Draft"}</span>
          {archived && <span className="chip">Archived</span>}
          {base?.proposed_by && <span className="chip">Proposed by {base.proposed_by}</span>}
        </div>
        {archived && <span className="muted xs">Read-only</span>}
        {!archived && base && (
          <div className="editor-head-meta">
            {!dirty && !conflict && (
              <span className="muted xs">Saved · {formatSkillDateTime(base.updated_at)}</span>
            )}
            <div className="editor-switch-group">
              <div className="editor-switch-row">
                <span className="editor-switch-label">{enabled ? "On" : "Off"}</span>
                <SkillSwitch
                  name={base.name}
                  enabled={enabled}
                  disabled={toggling || switchNeedsDescription}
                  describedBy={switchNeedsDescription ? SWITCH_HINT_ID : undefined}
                  onToggle={() => onToggleEnabled(base, !enabled)}
                />
              </div>
              {switchNeedsDescription && (
                <span id={SWITCH_HINT_ID} className="editor-switch-hint">
                  {NEEDS_DESCRIPTION_HINT}
                </span>
              )}
            </div>
          </div>
        )}
      </header>

      {actionError && (
        <div className="row skill-error-bar" role="alert">
          <span className="small err">{actionError}</span>
          <button type="button" className="btn-sm" onClick={() => setActionError(null)}>
            Dismiss
          </button>
        </div>
      )}

      {conflict && (
        <ConflictNotice
          serverSkill={conflict}
          hasDocDraftChanges={docsDirty}
          copied={copiedDraft}
          busy={busy}
          onLoadLatest={loadLatest}
          onCopyDraft={copyMyDraft}
        />
      )}

      {archived && (
        <div className="doc-archived-banner">
          <p>
            Archived skills are not offered to agents. Revision history, reference documents, and the on/off
            switch are kept.
          </p>
        </div>
      )}

      <div className="editor-body">
        <div className="field-group">
          <div className="field-head">
            <label className="label" htmlFor="skill-name">Name</label>
            <span className={`field-count${nameInvalid ? " is-err" : ""}`}>
              {nameChars}/{SKILL_NAME_MAX_CHARS}
            </span>
          </div>
          <input
            id="skill-name"
            className={`field${archived ? " field-readonly" : ""}${nameInvalid ? " field-invalid" : ""}`}
            value={name}
            readOnly={archived}
            aria-invalid={nameInvalid || undefined}
            aria-describedby={fieldErrors.name ? "skill-name-err" : undefined}
            placeholder="e.g. Concise status reply"
            onChange={(event) => {
              if (base && !archived) onEditStart(base.id);
              setName(event.target.value);
              if (fieldErrors.name) setFieldErrors((prev) => ({ ...prev, name: undefined }));
            }}
          />
          {fieldErrors.name && (
            <span id="skill-name-err" className="field-error" role="alert">
              {fieldErrors.name}
            </span>
          )}
        </div>

        <div className="field-group">
          <div className="field-head">
            <label className="label" htmlFor="skill-description">When to use</label>
            <span className={`field-count${descriptionInvalid ? " is-err" : ""}`}>
              {descriptionChars}/{SKILL_DESCRIPTION_MAX_CHARS}
            </span>
          </div>
          <textarea
            id="skill-description"
            className={`field field-desc${archived ? " field-readonly" : ""}${descriptionInvalid ? " field-invalid" : ""}`}
            rows={2}
            value={description}
            readOnly={archived}
            aria-invalid={descriptionInvalid || undefined}
            aria-describedby={descriptionDescribedBy}
            placeholder="Describe when agents should pick this skill…"
            onChange={(event) => {
              if (base && !archived) onEditStart(base.id);
              setDescription(event.target.value);
              if (fieldErrors.description) setFieldErrors((prev) => ({ ...prev, description: undefined }));
            }}
          />
          <span id="skill-description-help" className="field-help">
            Agents read this to decide when the skill fits.
          </span>
          {fieldErrors.description && (
            <span id="skill-description-err" className="field-error" role="alert">
              {fieldErrors.description}
            </span>
          )}
        </div>

        <div className="field-group field-group-grow">
          <div className="field-head">
            <label className="label" htmlFor="skill-instructions">Instructions (Markdown)</label>
            <span className={`field-count${instructionsInvalid ? " is-err" : ""}`}>
              {formatByteCount(instructionsBytes)} / 32 KB
            </span>
          </div>
          <textarea
            id="skill-instructions"
            className={`field mono editor-code${archived ? " field-readonly" : ""}${instructionsInvalid ? " field-invalid" : ""}`}
            value={instructions}
            readOnly={archived}
            aria-invalid={instructionsInvalid || undefined}
            aria-describedby={fieldErrors.instructions ? "skill-instructions-err" : undefined}
            placeholder="Write Markdown instructions for agents…"
            onChange={(event) => {
              if (base && !archived) onEditStart(base.id);
              setInstructions(event.target.value);
              if (fieldErrors.instructions) {
                setFieldErrors((prev) => ({ ...prev, instructions: undefined }));
              }
            }}
          />
          {fieldErrors.instructions && (
            <span id="skill-instructions-err" className="field-error" role="alert">
              {fieldErrors.instructions}
            </span>
          )}
        </div>

        <SkillDocumentsSection
          documents={documents}
          errors={combinedDocErrors}
          archived={archived}
          busy={busy}
          nextRevision={base ? base.revision + 1 : null}
          currentRevision={base ? base.revision : null}
          onAddFiles={handleAddFiles}
          onReplaceFile={handleReplaceFile}
          onRemove={handleRemoveDocument}
          onUndoRemove={handleUndoRemove}
          onPreview={openPreview}
        />
      </div>

      <footer className="editor-foot">
        {archived ? (
          <>
            <span className="muted xs">Restore this skill to edit it or turn it on again.</span>
            <button type="button" className="pri" disabled={busy} onClick={restore}>
              Restore
            </button>
          </>
        ) : (
          <>
            {base ? (
              <button type="button" className="btn danger" disabled={busy} onClick={archive}>
                Archive
              </button>
            ) : (
              <span className="muted xs">
                {fieldErrors.name ||
                fieldErrors.description ||
                fieldErrors.instructions ||
                combinedDocErrors.length > 0
                  ? "Fix the highlighted fields to save."
                  : ""}
              </span>
            )}
            <div className="editor-foot-actions">
              {footerNote && base && (
                <span className={dirty && !conflict ? "doc-foot-status" : "muted xs"}>
                  {dirty && !conflict && <i className="doc-foot-dot" aria-hidden="true" />}
                  {footerNote}
                </span>
              )}
              {!base && dirty && (
                <span className="doc-foot-status">
                  <i className="doc-foot-dot" aria-hidden="true" />
                  Unsaved changes
                </span>
              )}
              {readingFiles > 0 && (
                <span className="muted xs" role="status">
                  Reading files…
                </span>
              )}
              <button type="button" className="btn" disabled={!canDiscard} onClick={discardChanges}>
                Discard changes
              </button>
              <button type="button" className="pri" disabled={!canSave} onClick={submitSave}>
                Save
              </button>
            </div>
          </>
        )}
      </footer>

      {preview && (
        <DocumentPreviewModal
          name={documentName(preview.doc)}
          revisionLabel={previewRevisionLabel}
          skillName={base ? base.name : name.trim() || "New skill"}
          sizeBytes={documentSizeBytes(preview.doc)}
          content={preview.content}
          loading={preview.loading}
          error={preview.error}
          onRetry={
            preview.doc.status === "saved" || preview.doc.status === "removed"
              ? () => openPreview(preview.doc)
              : undefined
          }
          onClose={() => {
            previewReqRef.current += 1;
            setPreview(null);
          }}
        />
      )}
    </>
  );
}
