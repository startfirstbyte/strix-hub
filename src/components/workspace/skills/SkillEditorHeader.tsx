import type { SkillDetail, SkillSummary } from "../../../lib/api";
import { formatSkillDateTime } from "./format";
import { SWITCH_HINT_ID } from "./skillDraft";
import SkillSwitch, { NEEDS_DESCRIPTION_HINT } from "./SkillSwitch";

interface SavedSkillProps {
  enabled: boolean;
  toggling: boolean;
  /** True while the switch cannot turn the skill on for lack of a description. */
  switchBlocked: boolean;
  /** True while the draft matches the saved revision, so the header can say when it was saved. */
  showSavedAt: boolean;
  onToggleEnabled: (skill: Pick<SkillSummary, "id" | "name">, enabled: boolean) => void;
}

/** When the skill was saved, and its on/off switch. */
function SavedSkillMeta({ skill, enabled, toggling, switchBlocked, showSavedAt, onToggleEnabled }: SavedSkillProps & {
  skill: SkillDetail;
}) {
  return (
    <div className="editor-head-meta">
      {showSavedAt && (
        <span className="muted xs">Saved · {formatSkillDateTime(skill.updated_at)}</span>
      )}
      <div className="editor-switch-group">
        <div className="editor-switch-row">
          <span className="editor-switch-label">{enabled ? "On" : "Off"}</span>
          <SkillSwitch
            name={skill.name}
            enabled={enabled}
            disabled={toggling || switchBlocked}
            describedBy={switchBlocked ? SWITCH_HINT_ID : undefined}
            onToggle={() => onToggleEnabled(skill, !enabled)}
          />
        </div>
        {switchBlocked && (
          <span id={SWITCH_HINT_ID} className="editor-switch-hint">
            {NEEDS_DESCRIPTION_HINT}
          </span>
        )}
      </div>
    </div>
  );
}

/** The editor's title row: which skill and revision is open, and what applies to it as a whole. */
export default function SkillEditorHeader({ skill, ...meta }: SavedSkillProps & {
  /** The saved revision the draft works from; null for a new skill. */
  skill: SkillDetail | null;
}) {
  const archived = skill?.archived ?? false;
  return (
    <header className="editor-head">
      <div className="editor-title">
        <h2>{skill ? skill.name : "New skill"}</h2>
        <span className="chip plain">{skill ? `Revision ${skill.revision}` : "Draft"}</span>
        {archived && <span className="chip">Archived</span>}
        {skill?.proposed_by && <span className="chip">Proposed by {skill.proposed_by}</span>}
      </div>
      {archived && <span className="muted xs">Read-only</span>}
      {!archived && skill && <SavedSkillMeta skill={skill} {...meta} />}
    </header>
  );
}
