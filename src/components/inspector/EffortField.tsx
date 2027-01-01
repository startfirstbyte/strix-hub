import type { ModelChoice } from "./modelChoice";

/** The effort as a dropdown, for the compact one-row layout. */
export function EffortSelect({ choice, disabled, onPick }: {
  choice: ModelChoice;
  disabled: boolean;
  onPick: (level: string) => void;
}) {
  return (
    <label className="prov-effort">
      <span>Effort</span>
      <select
        className="field field-sm"
        value={choice.activeLevel}
        disabled={disabled}
        onChange={(e) => onPick(e.target.value)}
      >
        {choice.needsLevel && <option value="">Choose</option>}
        {choice.levels.map((level) => (
          <option key={level.id} value={level.id}>{level.label}</option>
        ))}
      </select>
    </label>
  );
}

/** The effort as a row of toggle buttons. */
export function EffortButtons({ choice, disabled, onPick }: {
  choice: ModelChoice;
  disabled: boolean;
  onPick: (level: string) => void;
}) {
  return (
    <div className="seg" role="group" aria-label="Effort" style={{ flexWrap: "wrap" }}>
      {choice.levels.map((level) => (
        <button
          key={level.id}
          type="button"
          aria-pressed={choice.activeLevel === level.id}
          disabled={disabled}
          onClick={() => onPick(level.id)}
        >
          {level.label}
        </button>
      ))}
    </div>
  );
}
