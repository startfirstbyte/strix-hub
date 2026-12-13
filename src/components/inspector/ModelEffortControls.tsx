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
  const family = props.model ? (inFamily ? hit![1] : props.model) : "";
  const familyEfforts = family ? (variants.get(family) ?? []) : [];
  const modelEffort = inFamily ? hit![2] : null;
  const hasCustomModel = Boolean(props.model && !order.includes(family));

  function pickFamily(next: string) {
    if (!next) return props.onChange(null, props.effort);
    const levels = variants.get(next) ?? [];
    if (levels.length === 0) return props.onChange(next, props.effort);
    // Keep the level you're choosing if there's a new line, or take high, or no more, head level.
    const want = modelEffort ?? props.effort;
    const level = want && levels.includes(want) ? want : levels.includes("high") ? "high" : levels[0];
    props.onChange(`${next}-${level}`, null);
  }

  const compact = Boolean(props.compact);

  return (
    <div
      className={compact ? "prov-pop-grid" : undefined}
      style={compact ? undefined : {
        display: "grid",
        gridTemplateColumns: `${props.labelWidth ?? 64}px minmax(0, 1fr)`,
        alignItems: "center",
        rowGap: 10,
        columnGap: 12,
      }}
    >
      <label className={compact ? "muted" : "small muted"} htmlFor={selectId}>
        Model
      </label>
      <div className="row" style={{ gap: 6 }}>
        {showInput ? (
          <input
            id={selectId}
            className={compact ? "field field-sm grow" : "field grow"}
            style={compact ? undefined : { padding: "6px 10px" }}
            placeholder="Default (Codex CLI)"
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
        ) : <select
          id={selectId}
          className={compact ? "field field-sm grow" : "field grow"}
          style={compact ? undefined : { padding: "6px 10px" }}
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
          <option value="">{isCodex ? "Default (Codex CLI)" : "Default"}</option>
          {order.map((m) => (
            <option key={m} value={m}>
              {m}
            </option>
          ))}
          {hasCustomModel && <option value={family}>{family}</option>}
          {isCodex && <option data-custom="true">Custom…</option>}
        </select>}
        {showInput && cliModels.length > 0 && (
          <button type="button" className={compact ? "btn-sm" : "btn"} disabled={props.disabled} onClick={() => setCustomCodex(false)}>
            List
          </button>
        )}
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
      </div>

      <span className={compact ? "muted" : "small muted"}>Effort</span>
      {familyEfforts.length > 0 ? (
        // Effort lies in the model name: each knot is a real variation of this line.
        <div className={compact ? "seg-sm" : "seg"} role="group" aria-label="Effort" style={compact ? undefined : { flexWrap: "wrap" }}>
          {familyEfforts.map((e) => (
            <button
              key={e}
              type="button"
              aria-pressed={modelEffort === e}
              disabled={props.disabled}
              onClick={() => props.onChange(`${family}-${e}`, null)}
            >
              {EFFORT_LABEL[e] ?? e}
            </button>
          ))}
        </div>
      ) : (
        // Model not carrying level in name (including Default of agy): select separate effort, Hub transmitting `--effort`.
        <div className={compact ? "seg-sm" : "seg"} role="group" aria-label="Effort" style={compact ? undefined : { flexWrap: "wrap" }}>
          <button
            type="button"
            aria-pressed={!props.effort}
            disabled={props.disabled}
            onClick={() => props.onChange(props.model, null)}
          >
            Default
          </button>
          {EFFORTS[props.provider].map((e) => (
            <button
              key={e.id}
              type="button"
              aria-pressed={props.effort === e.id}
              disabled={props.disabled}
              onClick={() => props.onChange(props.model, e.id)}
            >
              {e.label}
            </button>
          ))}
        </div>
      )}
    </div>
  );
}
