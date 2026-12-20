export const NEEDS_DESCRIPTION_HINT = "Add when to use this skill before turning it on.";

/** True when the skill is off and has no "When to use" text, so the Hub would refuse to turn it on. */
export function needsDescription(skill: { description: string; enabled: boolean }): boolean {
  return !skill.enabled && skill.description.trim() === "";
}

/** Switch that lets agents choose one skill. The list and the editor share it so both behave the same. */
export default function SkillSwitch({ name, enabled, disabled, describedBy, onToggle }: {
  name: string;
  enabled: boolean;
  disabled: boolean;
  /** Id of the text that explains why the switch is disabled. */
  describedBy?: string;
  onToggle: () => void;
}) {
  return (
    <button
      type="button"
      className="switch"
      role="switch"
      aria-checked={enabled}
      aria-label={`${enabled ? "Turn off" : "Turn on"} ${name}`}
      aria-describedby={describedBy}
      disabled={disabled}
      onClick={onToggle}
    >
      <i />
    </button>
  );
}
