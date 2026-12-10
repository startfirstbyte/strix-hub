import { useId, useState } from "react";
import { EFFORTS, type CliInfo, type Provider } from "../../lib/api";
import { Icon } from "../../lib/icons";

const EFFORT_SUFFIX = /^(.+)-(low|medium|high|xhigh|max)$/;
const EFFORT_ORDER = ["low", "medium", "high", "xhigh", "max"];
const EFFORT_LABEL: Record<string, string> = { low: "Low", medium: "Med", high: "High", xhigh: "XHigh", max: "Max" };

/**
 * Gom model theo dòng: `gemini-4-neon-high` → dòng `gemini-4-neon`, effort `high`.
 * Model của agy đã mang sẵn effort trong tên, nên UI chọn dòng rồi chọn mức
 * thay vì hiện cả danh sách dài lẫn ô Effort riêng (hai chỗ chọn mâu thuẫn).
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

/** Chọn model và effort cho một provider; dùng chung cho Providers và Add agent. */
export default function ModelEffortControls(props: {
  provider: Provider;
  model: string | null;
  effort: string | null;
  cli: CliInfo | undefined;
  refreshing: boolean;
  disabled: boolean;
  onRefresh: () => void;
  onChange: (nextModel: string | null, nextEffort: string | null) => void;
  /** Bề rộng cột nhãn (px), để khớp lưới của popup chứa nó. */
  labelWidth?: number;
  commitModelOnBlur?: boolean;
}) {
  const selectId = useId();
  const [modelDraft, setModelDraft] = useState<string | null>(null);
  const cliModels = props.cli?.models ?? [];
  const { order, variants } = modelFamilies(cliModels);
  // Model đang chọn thuộc dòng nào, ở mức nào (chỉ khi là biến thể có trong danh sách).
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
    // Giữ mức đang chọn nếu dòng mới có, không thì lấy high, không nữa thì mức đầu.
    const want = modelEffort ?? props.effort;
    const level = want && levels.includes(want) ? want : levels.includes("high") ? "high" : levels[0];
    props.onChange(`${next}-${level}`, null);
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
        {props.provider === "codex" ? (
          <input
            id={selectId}
            className="field grow"
            style={{ padding: "6px 10px" }}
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
          className="field grow"
          style={{ padding: "6px 10px" }}
          value={family}
          disabled={props.disabled}
          onChange={(e) => pickFamily(e.target.value)}
        >
          <option value="">Default</option>
          {order.map((m) => (
            <option key={m} value={m}>
              {m}
            </option>
          ))}
          {hasCustomModel && <option value={family}>{family}</option>}
        </select>}
        <button
          type="button"
          className="btn icon-btn"
          aria-label="Refresh models"
          title={props.cli?.version ? `${props.cli.version}` : "Refresh models"}
          disabled={props.refreshing || props.disabled}
          onClick={props.onRefresh}
        >
          {Icon.refresh(18)}
        </button>
      </div>

      <span className="small muted">Effort</span>
      {familyEfforts.length > 0 ? (
        // Effort nằm trong tên model: mỗi nút là một biến thể có thật của dòng này.
        <div className="seg" role="group" aria-label="Effort" style={{ flexWrap: "wrap" }}>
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
        // Model không mang mức trong tên (kể cả Default của agy): chọn effort riêng, Hub truyền `--effort`.
        <div className="seg" role="group" aria-label="Effort" style={{ flexWrap: "wrap" }}>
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
