import { useRef, useState } from "react";
import type { SkillDetail, SkillFieldErrors } from "../../../lib/api";
import { DOCUMENT_KIND, SCRIPT_KIND } from "./draftFiles";
import { useDraftFiles, type DraftFilesHost } from "./useDraftFiles";

type SkillDraftFilesHost = Pick<DraftFilesHost, "base" | "archived" | "skillLabel" | "aliveRef" | "onEditStart"> & {
  fieldErrors: SkillFieldErrors;
  clearFieldError: (field: "documents" | "scripts") => void;
};

/** The draft's reference documents and scripts, and how many picked files are still being read. */
export function useSkillDraftFiles(
  skill: SkillDetail | null,
  { fieldErrors, clearFieldError, ...editor }: SkillDraftFilesHost,
) {
  /** Files picked with Add or Replace whose bytes are still being read. Save waits for them. */
  const [readingFiles, setReadingFiles] = useState(0);
  const draftEpochRef = useRef(0);
  const fileHost = {
    ...editor,
    epochRef: draftEpochRef,
    onReadingChange: (delta: number) => setReadingFiles((count) => count + delta),
  };
  const docs = useDraftFiles(DOCUMENT_KIND, skill?.documents, {
    ...fileHost,
    hubErrors: fieldErrors.documents,
    clearHubErrors: () => clearFieldError("documents"),
  });
  const scripts = useDraftFiles(SCRIPT_KIND, skill?.scripts, {
    ...fileHost,
    hubErrors: fieldErrors.scripts,
    clearHubErrors: () => clearFieldError("scripts"),
  });

  /** The draft is gone, so a file still being read for it is ignored. */
  function abandonReads() {
    draftEpochRef.current += 1;
  }

  function startFrom(saved: SkillDetail) {
    abandonReads();
    docs.reset(saved.documents);
    scripts.reset(saved.scripts);
  }

  return { docs, scripts, readingFiles, abandonReads, startFrom };
}
