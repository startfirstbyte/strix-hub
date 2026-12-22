import { useRef, useState } from "react";
import type { SkillDetail, SkillFileInput } from "../../../lib/api";
import {
  activeDraftFiles,
  fileName,
  fileSizeBytes,
  hasFileChanges,
  initDraftFiles,
  readSelectedFile,
  validateCandidateFile,
  validateRestoreFile,
  type DraftFile,
  type FileKind,
  type FileMeta,
} from "./draftFiles";
import type { FilePreviewModalProps } from "./FilePreviewModal";

/** What the hook needs from the editor that owns the draft. */
export interface DraftFilesHost {
  base: SkillDetail | null;
  archived: boolean;
  /** Name shown in the preview footer. */
  skillLabel: string;
  aliveRef: { current: boolean };
  /** Bumped when the draft is replaced or discarded, so a file still being read is ignored. */
  epochRef: { current: number };
  /** Called with +n when n picked files start reading and -n when they finish. */
  onReadingChange: (delta: number) => void;
  /** Called before the first change to a saved skill, so the list can mark it edited. */
  onEditStart: (id: number) => void;
  /** Errors the Hub returned for this kind of file on the last save. */
  hubErrors: readonly string[] | undefined;
  clearHubErrors: () => void;
}

interface PreviewState<M extends FileMeta> {
  file: DraftFile<M>;
  content: string | null;
  loading: boolean;
  error: string | null;
}

/**
 * The draft list of one kind of file (reference documents or scripts) in the skill editor:
 * add, replace, remove, undo, preview, and the read-race rules that keep Save honest.
 */
export function useDraftFiles<M extends FileMeta>(
  kind: FileKind,
  initial: readonly M[] | undefined,
  host: DraftFilesHost,
) {
  const { base, archived, aliveRef, epochRef } = host;
  const [files, setFiles] = useState<DraftFile<M>[]>(() => initDraftFiles(initial));
  const [localErrors, setLocalErrors] = useState<string[]>([]);
  const [preview, setPreview] = useState<PreviewState<M> | null>(null);
  const filesRef = useRef(files);
  const nextNewKeyRef = useRef(1);
  const previewReqRef = useRef(0);
  /** The latest Replace request for each file key. Remove or a newer Replace drops older ones. */
  const replaceReqsRef = useRef<Map<string, number>>(new Map());
  const nextReplaceReqRef = useRef(1);
  const cachedContentsRef = useRef<Map<number, string>>(new Map());

  function replaceFiles(next: DraftFile<M>[]) {
    filesRef.current = next;
    setFiles(next);
  }

  function markEdited() {
    if (base && !archived) host.onEditStart(base.id);
  }

  function clearHubErrors() {
    setLocalErrors([]);
    if (host.hubErrors) host.clearHubErrors();
  }

  /** Put the draft back to a saved revision's files. */
  function reset(saved: readonly M[] | undefined) {
    cachedContentsRef.current.clear();
    replaceReqsRef.current.clear();
    previewReqRef.current += 1;
    replaceFiles(initDraftFiles(saved));
    setLocalErrors([]);
    setPreview(null);
  }

  /** Read picked files while Save stays disabled, so a save never misses a file still being read. */
  async function readPickedFiles(picked: readonly File[]) {
    host.onReadingChange(picked.length);
    try {
      return await Promise.all(picked.map((file) => readSelectedFile(kind, file)));
    } finally {
      if (aliveRef.current) host.onReadingChange(-picked.length);
    }
  }

  function addFiles(list: FileList) {
    const picked = Array.from(list);
    if (picked.length === 0 || archived) return;
    const epoch = epochRef.current;
    void (async () => {
      const readResults = await readPickedFiles(picked);
      if (!aliveRef.current || epochRef.current !== epoch) return;
      const errors: string[] = [];
      const baseline = filesRef.current;
      let next = baseline;
      for (const result of readResults) {
        if (!result.ok) {
          errors.push(result.error);
          continue;
        }
        const problem = validateCandidateFile(kind, result.name, result.content, next);
        if (problem) {
          errors.push(problem);
          continue;
        }
        const key = `new-${nextNewKeyRef.current++}`;
        next = [
          ...next,
          { status: "new", key, name: result.name, content: result.content, sizeBytes: result.sizeBytes },
        ];
      }
      if (next !== baseline) {
        markEdited();
        replaceFiles(next);
      }
      setLocalErrors(errors);
      if (host.hubErrors) host.clearHubErrors();
    })();
  }

  function replaceFile(key: string, file: File) {
    if (archived) return;
    const epoch = epochRef.current;
    const request = nextReplaceReqRef.current++;
    replaceReqsRef.current.set(key, request);
    void (async () => {
      const [result] = await readPickedFiles([file]);
      if (!aliveRef.current || epochRef.current !== epoch) return;
      // Remove, or a newer Replace of the same file, makes this read stale.
      if (replaceReqsRef.current.get(key) !== request) return;
      replaceReqsRef.current.delete(key);
      if (!result.ok) {
        setLocalErrors([result.error]);
        return;
      }
      const current = filesRef.current;
      if (!current.some((item) => item.key === key && item.status !== "removed")) return;
      const problem = validateCandidateFile(kind, result.name, result.content, current, key);
      if (problem) {
        setLocalErrors([problem]);
        return;
      }
      markEdited();
      replaceFiles(
        current.map((item): DraftFile<M> => {
          if (item.key !== key) return item;
          const edit = { name: result.name, content: result.content, sizeBytes: result.sizeBytes };
          return item.status === "new"
            ? { status: "new", key: item.key, ...edit }
            : { status: "replaced", key: item.key, meta: item.meta, ...edit };
        }),
      );
      clearHubErrors();
    })();
  }

  function removeFile(key: string) {
    if (archived) return;
    markEdited();
    replaceReqsRef.current.delete(key);
    replaceFiles(
      filesRef.current.flatMap((item): DraftFile<M>[] => {
        if (item.key !== key) return [item];
        if (item.status === "new") return [];
        return [{ status: "removed", key: item.key, meta: item.meta }];
      }),
    );
    clearHubErrors();
  }

  function undoRemove(key: string) {
    if (archived) return;
    const current = filesRef.current;
    const target = current.find((item) => item.key === key && item.status === "removed");
    if (!target || target.status !== "removed") return;
    const problem = validateRestoreFile(kind, target.meta, current);
    if (problem) {
      setLocalErrors([problem]);
      return;
    }
    replaceFiles(
      current.map((item): DraftFile<M> =>
        item.key === key && item.status === "removed"
          ? { status: "saved", key: item.key, meta: item.meta }
          : item,
      ),
    );
    clearHubErrors();
  }

  function openPreview(file: DraftFile<M>) {
    if (file.status === "new" || file.status === "replaced") {
      setPreview({ file, content: file.content, loading: false, error: null });
      return;
    }
    const cached = cachedContentsRef.current.get(file.meta.id);
    if (cached !== undefined) {
      setPreview({ file, content: cached, loading: false, error: null });
      return;
    }
    if (!base) return;
    const requestId = ++previewReqRef.current;
    const fileId = file.meta.id;
    setPreview({ file, content: null, loading: true, error: null });
    void kind
      .load(base.id, base.revision, fileId)
      .then((loaded) => {
        cachedContentsRef.current.set(fileId, loaded.content);
        if (!aliveRef.current || previewReqRef.current !== requestId) return;
        setPreview({ file, content: loaded.content, loading: false, error: null });
      })
      .catch((error: unknown) => {
        if (!aliveRef.current || previewReqRef.current !== requestId) return;
        setPreview({ file, content: null, loading: false, error: String(error) });
      });
  }

  /** The files to send on save: unsaved content as picked, saved content fetched from the Hub once. */
  async function resolveInputs(
    current: SkillDetail | null,
    draftFiles: readonly DraftFile<M>[],
  ): Promise<SkillFileInput[]> {
    return Promise.all(
      activeDraftFiles(draftFiles).map(async (item) => {
        if (item.status === "new" || item.status === "replaced") {
          return { name: item.name, content: item.content };
        }
        const cached = cachedContentsRef.current.get(item.meta.id);
        if (cached !== undefined) {
          return { name: item.meta.name, content: cached };
        }
        if (!current) {
          throw new Error(`Could not read ${item.meta.name}: missing saved revision.`);
        }
        const loaded = await kind.load(current.id, current.revision, item.meta.id);
        cachedContentsRef.current.set(item.meta.id, loaded.content);
        return { name: item.meta.name, content: loaded.content };
      }),
    );
  }

  const previewProps: FilePreviewModalProps | null = preview && {
    noun: kind.noun,
    name: fileName(preview.file),
    typeLabel: kind.typeLabel(fileName(preview.file)),
    revisionLabel:
      preview.file.status === "new" || preview.file.status === "replaced"
        ? "Draft"
        : base
          ? `Revision ${base.revision}`
          : "Draft",
    skillName: host.skillLabel,
    sizeBytes: fileSizeBytes(preview.file),
    content: preview.content,
    loading: preview.loading,
    error: preview.error,
    onRetry:
      preview.file.status === "saved" || preview.file.status === "removed"
        ? () => openPreview(preview.file)
        : undefined,
    onClose: () => {
      previewReqRef.current += 1;
      setPreview(null);
    },
  };

  return {
    files,
    errors: [...localErrors, ...(host.hubErrors ?? [])],
    dirty: hasFileChanges(files),
    addFiles,
    replaceFile,
    removeFile,
    undoRemove,
    openPreview,
    previewProps,
    resolveInputs,
    reset,
  };
}
