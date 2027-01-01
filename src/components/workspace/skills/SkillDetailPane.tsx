import type { ReactNode } from "react";
import type { SkillSummary } from "../../../lib/api";
import { Icon } from "../../../lib/icons";
import SkillEditor, { type SkillEditorProps } from "./SkillEditor";
import type { useSkillDetail, useSkillList } from "./useSkillReads";

/** What the screen does for whichever editor is open. */
export type SkillEditorHandlers = Pick<
  SkillEditorProps,
  | "onToggleEnabled"
  | "onEditStart"
  | "onSaved"
  | "onLoadLatest"
  | "onArchived"
  | "onRestored"
  | "onDiscardNew"
>;

/** A line that stands in for the editor; with `onRetry` it reports a failed read. */
function DetailMessage({ onRetry, children }: { onRetry?: () => void; children: ReactNode }) {
  return (
    <div className="empty-state" role={onRetry ? "alert" : undefined}>
      <p className={onRetry ? "small err" : "muted small"}>{children}</p>
      {onRetry && (
        <button type="button" className="btn" onClick={onRetry}>
          Retry
        </button>
      )}
    </div>
  );
}

function EmptyLibrary({ onNewSkill }: { onNewSkill: () => void }) {
  return (
    <div className="empty-state">
      <div className="empty-icon" aria-hidden="true">
        {Icon.book(24)}
      </div>
      <h2>No skills yet</h2>
      <p className="soft small">
        Reusable Markdown instructions. Turn a skill on and agents use it when it fits.
      </p>
      <button type="button" className="pri" onClick={onNewSkill}>
        {Icon.plus(16)}
        <span>New skill</span>
      </button>
    </div>
  );
}

/** The detail pane: the editor, or the state that stands in until it has a skill to edit. */
export default function SkillDetailPane({
  creating,
  archived,
  list,
  selected,
  detail,
  toggling,
  editor,
  onNewSkill,
}: {
  creating: boolean;
  archived: boolean;
  list: ReturnType<typeof useSkillList>;
  /** The list's entry for the shown skill, which holds its on/off state. */
  selected: SkillSummary | undefined;
  detail: ReturnType<typeof useSkillDetail>;
  toggling: boolean;
  editor: SkillEditorHandlers;
  onNewSkill: () => void;
}) {
  if (creating) {
    return <SkillEditor key="new" skill={null} enabled={false} toggling={false} {...editor} />;
  }
  if (list.loading) return <DetailMessage>Loading skills…</DetailMessage>;
  if (list.failed) return <DetailMessage onRetry={list.retry}>Could not load skills: {list.error}</DetailMessage>;
  if (!archived && list.skills.length === 0) return <EmptyLibrary onNewSkill={onNewSkill} />;
  if (list.skills.length === 0) return <DetailMessage>No archived skills.</DetailMessage>;
  if (!selected) return <DetailMessage>No matching skills.</DetailMessage>;
  // Nothing reads the detail again while the editor is open, so this never removes a draft.
  if (detail.error) return <DetailMessage onRetry={detail.retry}>Could not load skill: {detail.error}</DetailMessage>;
  if (!detail.skill) return <DetailMessage>Loading skill…</DetailMessage>;
  return (
    <SkillEditor
      key={`skill-${detail.skill.id}-${detail.skill.archived ? "archived" : "active"}`}
      skill={detail.skill}
      enabled={selected.enabled}
      toggling={toggling}
      {...editor}
    />
  );
}
