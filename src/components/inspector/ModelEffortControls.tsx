import { useId, useState } from "react";
import { EFFORTS, type CliInfo, type Provider } from "../../lib/api";
import { Icon } from "../../lib/icons";

const EFFORT_SUFFIX = /^(.+)-(low|medium|high|xhigh|max)$/;
const EFFORT_ORDER = ["low", "medium", "high", "xhigh", "max"];
const EFFORT_LABEL: Record<string, string> = { low: "Low", medium: "Med", high: "High", xhigh: "XHigh", max: "Max" };

/**
 * The `gemini-4-neon-high` → `gemini-4-neon` line, effort `high`.
 * The model of agy already has effort in the name, so the UI chooses the line and then the level.
 * Instead of having both long lists and separate Effort cells.
 */
function modelFamilies(models: string[]): { order: string[]; variants: Map<string, string[]> } {
  const order: string[] = [];
  const variants = new Map<string, string[]>();
  for (const m of models) {
    const hit = EFFORT_SUFFIX.exec(m);
    const base = hit ? hit[1] : m;
    if (!variants.has(base)) {
      variants.set(base, []);
      order.push(base);
    }
    if (hit) variants.get(base)!.push(hit[2]);
  }
  for (const list of variants.values()) {
    list.sort((a, b) => EFFORT_ORDER.indexOf(a) - EFFORT_ORDER.indexOf(b));
  }
  return { order, variants };
}

/** The level to use on another line: the wanted one if that line has it, else high, else its first. */
function levelForFamily(levels: string[], want: string | null): string {
  if (want && levels.includes(want)) return want;
  return levels.includes("high") ? "high" : levels[0];
}

/** The text that stands for leaving the model to the CLI. */
function defaultModelLabel(defaultModel: string | null | undefined, compact: boolean, isCodex: boolean): string {
  if (defaultModel) return `${defaultModel} (default)`;
  if (compact) return "Default model";
  return isCodex ? "Default (Codex CLI)" : "Default";
}

/** Select the model and effort for a provider; common use for Providers and Add agents. */
export default function ModelEffortControls(props: {
  provider: Provider;
  model: string | null;
  effort: string | null;
  cli: CliInfo | undefined;
  refreshing: boolean;
  disabled: boolean;
  onRefresh: () => void;
  onChange: (nextModel: string | null, nextEffort: string | null) => void;
  /** Over the width of the label column (px), so that the popup's grid joints contain it. */
  labelWidth?: number;
  commitModelOnBlur?: boolean;
  compact?: boolean;
}) {
  const selectId = useId();
  const [modelDraft, setModelDraft] = useState<string | null>(null);
  const [customCodex, setCustomCodex] = useState(false);
  const isCodex = props.provider === "codex";
  const cliModels = (props.cli?.models ?? []).filter((model) => !isCodex || model !== "default");
  const showInput = isCodex && (customCodex || cliModels.length === 0);
  const { order, variants } = isCodex
    ? { order: cliModels, variants: new Map<string, string[]>() }
    : modelFamilies(cliModels);
  // The model is selecting which line, to what extent (only if the variation is in the list).
  const hit = props.model ? EFFORT_SUFFIX.exec(props.model) : null;
  const inFamily = Boolean(hit && variants.get(hit[1])?.includes(hit[2]));
  const family = inFamily ? hit![1] : (props.model ?? "");
  const familyEfforts = family ? (variants.get(family) ?? []) : [];
  const modelEffort = inFamily ? hit![2] : null;
  const hasCustomModel = Boolean(props.model && !order.includes(family));

  function pickFamily(next: string) {
    if (!next) return props.onChange(null, props.effort);
    const levels = variants.get(next) ?? [];
    if (levels.length === 0) return props.onChange(next, props.effort);
    // Keep the level you're choosing if there's a new line, or take high, or no more, head level.
    const level = levelForFamily(levels, modelEffort ?? props.effort);
    props.onChange(`${next}-${level}`, null);
  }

  const compact = Boolean(props.compact);
  const defaultEffort = props.cli?.default_effort;
  const defaultModelText = defaultModelLabel(props.cli?.default_model, compact, isCodex);
  const defaultEffortText = defaultEffort ? `Default (${EFFORT_LABEL[defaultEffort] ?? defaultEffort})` : "Default";
  const levels = familyEfforts.length > 0
    // Effort lies in the model name: each level is a real variation of this line.
    ? familyEfforts.map((id) => ({ id, label: EFFORT_LABEL[id] ?? id }))
    // Model not carrying level in name (including Default of agy): select separate effort, Hub transmitting `--effort`.
    : [{ id: "", label: defaultEffortText }, ...EFFORTS[props.provider]];
  const activeLevel = familyEfforts.length > 0 ? (modelEffort ?? "") : (props.effort ?? "");

  function pickEffort(next: string) {
    if (familyEfforts.length > 0) props.onChange(`${family}-${next}`, null);
    else props.onChange(props.model, next || null);
  }

  const modelControl = showInput ? (
    <input
      id={selectId}
      className={compact ? "field field-sm grow" : "field grow"}
      style={compact ? undefined : { padding: "6px 10px" }}
      aria-label={compact ? "Model" : undefined}
      placeholder={defaultModelText}
      value={modelDraft ?? props.model ?? ""}
      disabled={props.disabled}
      onChange={(e) => {
        const value = e.target.value;
        if (props.commitModelOnBlur) {
          setModelDraft(value);
        } else {
          props.onChange(value || null, props.effort);
        }
      }}
      onBlur={() => {
        if (modelDraft === null) return;
        setModelDraft(null);
        const model = modelDraft.trim() || null;
        if (model !== props.model) props.onChange(model, props.effort);
      }}
      onKeyDown={(e) => {
        if (props.commitModelOnBlur && e.key === "Enter" && !e.nativeEvent.isComposing) {
          e.preventDefault();
          e.currentTarget.blur();
        }
      }}
    />
  ) : (
    <select
      id={selectId}
      className={compact ? "field field-sm grow" : "field grow"}
      style={compact ? undefined : { padding: "6px 10px" }}
      aria-label={compact ? "Model" : undefined}
      value={family}
      disabled={props.disabled}
      onChange={(e) => {
        if (isCodex && e.target.selectedOptions[0].dataset.custom) {
          setCustomCodex(true);
          return;
        }
        pickFamily(e.target.value);
      }}
    >
      <option value="">{defaultModelText}</option>
      {order.map((m) => (
        <option key={m} value={m}>
          {m}
        </option>
      ))}
      {hasCustomModel && <option value={family}>{family}</option>}
      {isCodex && <option data-custom="true">Custom…</option>}
    </select>
  );

  const listButton = showInput && cliModels.length > 0 && (
    <button type="button" className={compact ? "btn-sm" : "btn"} disabled={props.disabled} onClick={() => setCustomCodex(false)}>
      List
    </button>
  );

  const refreshButton = (
    <button
      type="button"
      className={compact ? "btn icon-btn-sm" : "btn icon-btn"}
      aria-label="Refresh models"
      title={props.cli?.version ? `${props.cli.version}` : "Refresh models"}
      disabled={props.refreshing || props.disabled}
      onClick={props.onRefresh}
    >
      {Icon.refresh(compact ? 14 : 18)}
    </button>
  );

  if (compact) {
    return (
      <div className="prov-selects">
        {modelControl}
        {listButton}
        <label className="prov-effort">
          <span>Effort</span>
          <select
            className="field field-sm"
            value={activeLevel}
            disabled={props.disabled}
            onChange={(e) => pickEffort(e.target.value)}
          >
            {/* A family can be set without a level, which none of its options stands for. */}
            {familyEfforts.length > 0 && !modelEffort && <option value="">Choose</option>}
            {levels.map((level) => (
              <option key={level.id} value={level.id}>{level.label}</option>
            ))}
          </select>
        </label>
        {refreshButton}
      </div>
    );
  }

  return (
    <div
      style={{
        display: "grid",
        gridTemplateColumns: `${props.labelWidth ?? 64}px minmax(0, 1fr)`,
        alignItems: "center",
        rowGap: 10,
        columnGap: 12,
      }}
    >
      <label className="small muted" htmlFor={selectId}>
        Model
      </label>
      <div className="row" style={{ gap: 6 }}>
        {modelControl}
        {listButton}
        {refreshButton}
      </div>

      <span className="small muted">Effort</span>
      <div className="seg" role="group" aria-label="Effort" style={{ flexWrap: "wrap" }}>
        {levels.map((level) => (
          <button
            key={level.id}
            type="button"
            aria-pressed={activeLevel === level.id}
            disabled={props.disabled}
            onClick={() => pickEffort(level.id)}
          >
            {level.label}
          </button>
        ))}
      </div>
    </div>
  );
}
