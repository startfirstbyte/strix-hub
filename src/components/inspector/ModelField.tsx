import { Icon } from "../../lib/icons";
import type { ModelChoice } from "./modelChoice";

const inputClass = (compact: boolean) => (compact ? "field field-sm grow" : "field grow");
const inputStyle = (compact: boolean) => (compact ? undefined : { padding: "6px 10px" });

/** The model typed as text, for a Codex model the CLI does not list. */
export function ModelInput(props: {
  id: string;
  compact: boolean;
  placeholder: string;
  model: string | null;
  effort: string | null;
  /** Typed text that is not sent yet; only used with `commitOnBlur`. */
  draft: string | null;
  onDraft: (draft: string | null) => void;
  disabled: boolean;
  commitOnBlur?: boolean;
  onChange: (nextModel: string | null, nextEffort: string | null) => void;
}) {
  const { compact, draft } = props;
  return (
    <input
      id={props.id}
      className={inputClass(compact)}
      style={inputStyle(compact)}
      aria-label={compact ? "Model" : undefined}
      placeholder={props.placeholder}
      value={draft ?? props.model ?? ""}
      disabled={props.disabled}
      onChange={(e) => {
        const value = e.target.value;
        if (props.commitOnBlur) {
          props.onDraft(value);
        } else {
          props.onChange(value || null, props.effort);
        }
      }}
      onBlur={() => {
        if (draft === null) return;
        props.onDraft(null);
        const model = draft.trim() || null;
        if (model !== props.model) props.onChange(model, props.effort);
      }}
      onKeyDown={(e) => {
        if (props.commitOnBlur && e.key === "Enter" && !e.nativeEvent.isComposing) {
          e.preventDefault();
          e.currentTarget.blur();
        }
      }}
    />
  );
}

/** The model picked from the CLI's list; Codex also offers to type one. */
export function ModelSelect(props: {
  id: string;
  compact: boolean;
  defaultLabel: string;
  choice: ModelChoice;
  offersCustom: boolean;
  disabled: boolean;
  onPick: (family: string) => void;
  onCustom: () => void;
}) {
  const { compact, choice } = props;
  return (
    <select
      id={props.id}
      className={inputClass(compact)}
      style={inputStyle(compact)}
      aria-label={compact ? "Model" : undefined}
      value={choice.family}
      disabled={props.disabled}
      onChange={(e) => {
        if (props.offersCustom && e.target.selectedOptions[0].dataset.custom) {
          props.onCustom();
          return;
        }
        props.onPick(e.target.value);
      }}
    >
      <option value="">{props.defaultLabel}</option>
      {choice.order.map((m) => (
        <option key={m} value={m}>
          {m}
        </option>
      ))}
      {choice.hasCustomModel && <option value={choice.family}>{choice.family}</option>}
      {props.offersCustom && <option data-custom="true">Custom…</option>}
    </select>
  );
}

export function RefreshModelsButton(props: {
  compact: boolean;
  version: string | null | undefined;
  disabled: boolean;
  onRefresh: () => void;
}) {
  return (
    <button
      type="button"
      className={props.compact ? "btn icon-btn-sm" : "btn icon-btn"}
      aria-label="Refresh models"
      title={props.version ? `${props.version}` : "Refresh models"}
      disabled={props.disabled}
      onClick={props.onRefresh}
    >
      {Icon.refresh(props.compact ? 14 : 18)}
    </button>
  );
}
