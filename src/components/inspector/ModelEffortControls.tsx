import { useId, useState } from "react";
import type { CliInfo, Provider } from "../../lib/api";
import { EffortButtons, EffortSelect } from "./EffortField";
import { defaultModelLabel, pickedEffort, pickedFamily, readModelChoice } from "./modelChoice";
import { ModelInput, ModelSelect, RefreshModelsButton } from "./ModelField";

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
  const compact = Boolean(props.compact);
  const choice = readModelChoice(props.provider, props.cli, props.model, props.effort);
  const showInput = isCodex && (customCodex || choice.cliModels.length === 0);
  const defaultModelText = defaultModelLabel(props.cli?.default_model, compact, isCodex);

  function pickEffort(next: string) {
    props.onChange(...pickedEffort(choice, next, props.model));
  }

  const modelControl = showInput ? (
    <ModelInput
      id={selectId}
      compact={compact}
      placeholder={defaultModelText}
      model={props.model}
      effort={props.effort}
      draft={modelDraft}
      onDraft={setModelDraft}
      disabled={props.disabled}
      commitOnBlur={props.commitModelOnBlur}
      onChange={props.onChange}
    />
  ) : (
    <ModelSelect
      id={selectId}
      compact={compact}
      defaultLabel={defaultModelText}
      choice={choice}
      offersCustom={isCodex}
      disabled={props.disabled}
      onPick={(family) => props.onChange(...pickedFamily(choice, family, props.effort))}
      onCustom={() => setCustomCodex(true)}
    />
  );

  const listButton = showInput && choice.cliModels.length > 0 && (
    <button type="button" className={compact ? "btn-sm" : "btn"} disabled={props.disabled} onClick={() => setCustomCodex(false)}>
      List
    </button>
  );

  const refreshButton = (
    <RefreshModelsButton
      compact={compact}
      version={props.cli?.version}
      disabled={props.refreshing || props.disabled}
      onRefresh={props.onRefresh}
    />
  );

  if (compact) {
    return (
      <div className="prov-selects">
        {modelControl}
        {listButton}
        <EffortSelect choice={choice} disabled={props.disabled} onPick={pickEffort} />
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
      <EffortButtons choice={choice} disabled={props.disabled} onPick={pickEffort} />
    </div>
  );
}
