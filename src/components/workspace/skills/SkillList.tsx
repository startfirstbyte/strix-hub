import type { SkillSummary } from "../../../lib/api";
import { fileCountNote, formatSkillDate } from "./format";
import SkillSwitch, { needsDescription, NEEDS_DESCRIPTION_HINT } from "./SkillSwitch";

/** The switch of an active skill's row, with the hidden text that explains a disabled one. */
function RowSwitch({ item, toggling, onToggle }: { item: SkillSummary; toggling: boolean; onToggle: () => void }) {
  const blocked = needsDescription(item);
  const hintId = `skill-switch-hint-${item.id}`;
  return (
    <>
      <SkillSwitch
        name={item.name}
        enabled={item.enabled}
        disabled={toggling || blocked}
        describedBy={blocked ? hintId : undefined}
        onToggle={onToggle}
      />
      {blocked && (
        <span id={hintId} className="visually-hidden">
          {NEEDS_DESCRIPTION_HINT}
        </span>
      )}
    </>
  );
}

function SkillRow({ item, archived, current, toggling, onSelect, onToggle }: {
  item: SkillSummary;
  archived: boolean;
  current: boolean;
  toggling: boolean;
  onSelect: () => void;
  onToggle: () => void;
}) {
  const off = !archived && !item.enabled;
  return (
    <div className={`skill-list-row${off ? " is-off" : ""}`}>
      <button
        type="button"
        className="list-item-btn"
        aria-current={current ? "true" : undefined}
        onClick={onSelect}
      >
        <span className="list-item-title cut">{item.name}</span>
        <span className="list-item-meta">
          {off && <><span className="skill-state-off">Off</span> · </>}
          {item.proposed_by && `Proposed by ${item.proposed_by} · `}
          Revision {item.revision}
          {fileCountNote(item.document_count, "document")}
          {fileCountNote(item.script_count, "script")}
          {" · "}edited {formatSkillDate(item.updated_at)}
        </span>
      </button>
      {!archived && <RowSwitch item={item} toggling={toggling} onToggle={onToggle} />}
    </div>
  );
}

/** The rows of the skill list, led by the draft of a new skill while one is open. */
export default function SkillList({ skills, creating, archived, selectedId, toggling, onSelect, onToggle }: {
  skills: SkillSummary[];
  creating: boolean;
  archived: boolean;
  selectedId: number | null;
  toggling: boolean;
  onSelect: (id: number) => void;
  onToggle: (skill: SkillSummary, enabled: boolean) => void;
}) {
  return (
    <ul className="list split-items">
      {creating && (
        <li>
          <button type="button" className="list-item-btn" aria-current="true">
            <span className="list-item-title cut">Untitled skill</span>
            <span className="list-item-meta">Draft · unsaved</span>
          </button>
        </li>
      )}
      {skills.map((item) => (
        <li key={item.id}>
          <SkillRow
            item={item}
            archived={archived}
            current={!creating && item.id === selectedId}
            toggling={toggling}
            onSelect={() => onSelect(item.id)}
            onToggle={() => onToggle(item, !item.enabled)}
          />
        </li>
      ))}
    </ul>
  );
}
