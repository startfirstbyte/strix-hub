import type { CliInfo, Label, Provider } from "../../../lib/api";
import { Icon } from "../../../lib/icons";
import { PROVIDERS } from "../../../lib/providers";
import LabelPicker from "../../providers/LabelPicker";

export interface ProviderState {
  provider: Provider;
  enabled: boolean;
  label_ids: number[];
  model: string | null;
  effort: string | null;
}

export default function ProviderConfigList({
  loading,
  loadError,
  onRetry,
  providers,
  clis,
  masterProviderId,
  allLabels,
  busy,
  onToggleProvider,
  onMakeMaster,
  onToggleLabel,
  onLabelCreated,
}: {
  loading: boolean;
  loadError: string | null;
  onRetry: () => void;
  providers: ProviderState[];
  clis: Record<Provider, CliInfo | undefined>;
  masterProviderId: Provider | null;
  allLabels: Label[];
  busy: boolean;
  onToggleProvider: (target: Provider) => void;
  onMakeMaster: (target: Provider) => void;
  onToggleLabel: (target: Provider, labelId: number) => void;
  onLabelCreated: (target: Provider, label: Label) => void;
}) {
  if (loading) {
    return (
      <div className="providers-card">
        <div className="prov-row">
          <p className="small muted" role="status" style={{ margin: 0 }}>
            Loading providers and labels…
          </p>
        </div>
      </div>
    );
  }

  if (loadError) {
    return (
      <div className="providers-card">
        <div className="prov-row">
          <p className="small err" role="alert" style={{ margin: 0 }}>
            {loadError}
          </p>
          <div>
            <button type="button" className="btn small" onClick={onRetry}>
              Retry
            </button>
          </div>
        </div>
      </div>
    );
  }

  return (
    <div className="providers-card">
      {PROVIDERS.map((meta) => {
        const state = providers.find((provider) => provider.provider === meta.id);
        const cli = clis[meta.id];
        const missing = Boolean(cli && !cli.path);
        const enabled = !missing && !!state?.enabled;
        const isMaster = enabled && meta.id === masterProviderId;

        return (
          <div key={meta.id} className="prov-row" role="group" aria-label={meta.title}>
            <div className="prov-head">
              <button
                type="button"
                role="switch"
                className="switch"
                aria-checked={enabled}
                aria-label={`Use ${meta.title}`}
                disabled={missing || busy}
                onClick={() => onToggleProvider(meta.id)}
              >
                <i />
              </button>
              <span className={`pdot ${meta.dotClass}`} aria-hidden="true" />
              <span className="prov-name">{meta.title}</span>
              <span className="small muted grow">{meta.subtitle}</span>
              {enabled && (
                <button
                  type="button"
                  role="radio"
                  className="master-pill"
                  aria-checked={isMaster}
                  disabled={busy}
                  onClick={() => onMakeMaster(meta.id)}
                >
                  {Icon.star(14, isMaster)}
                  {isMaster ? "Master" : "Make Master"}
                </button>
              )}
            </div>
            {missing && (
              <p className="small err" style={{ margin: 0, paddingLeft: 48 }}>
                {meta.missingMessage}
              </p>
            )}
            <LabelPicker
              allLabels={allLabels}
              selectedIds={state?.label_ids ?? []}
              providerName={meta.title}
              disabled={!enabled || busy}
              onToggle={(id) => onToggleLabel(meta.id, id)}
              onLabelCreated={(label) => onLabelCreated(meta.id, label)}
            />
          </div>
        );
      })}
    </div>
  );
}
