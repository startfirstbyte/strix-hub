import type { FileMeta } from "./draftFiles";
import SkillFilesSection, { type FileSectionCopy } from "./SkillFilesSection";
import type { useDraftFiles } from "./useDraftFiles";

/** The editor's section for one kind of draft file. */
export default function DraftFilesSection<M extends FileMeta>({ copy, draft, revision, archived, busy }: {
  copy: FileSectionCopy;
  draft: ReturnType<typeof useDraftFiles<M>>;
  /** The saved revision the draft works from; null for a new skill. */
  revision: number | null;
  archived: boolean;
  busy: boolean;
}) {
  return (
    <SkillFilesSection
      copy={copy}
      files={draft.files}
      errors={draft.errors}
      archived={archived}
      busy={busy}
      nextRevision={revision === null ? null : revision + 1}
      currentRevision={revision}
      onAddFiles={draft.addFiles}
      onReplaceFile={draft.replaceFile}
      onRemove={draft.removeFile}
      onUndoRemove={draft.undoRemove}
      onPreview={draft.openPreview}
    />
  );
}
