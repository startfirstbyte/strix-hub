import { useState } from "react";
import { hub, type CliInfo, type Label, type RoomInfo } from "../../lib/api";
import { Icon } from "../../lib/icons";
import type { PROVIDERS } from "../../lib/providers";
import LabelPicker from "../providers/LabelPicker";
import ModelEffortControls from "./ModelEffortControls";
import { resolveAgentModel, type AgentModel } from "./agentModel";
import ProviderItem, { focusRow } from "./ProviderItem";
import type { useProviderChanges } from "./useProviderChanges";

const EMPTY_DRAFT = { labelIds: [] as number[], selection: null as AgentModel | null };

/** A provider that is not in the room yet. The draft stays while the menu is open. */
export default function AddProviderItem(props: {
  room: RoomInfo;
  provider: (typeof PROVIDERS)[number];
  allLabels: Label[];
  cli: CliInfo | undefined;
  refreshing: boolean;
  onRefreshModels: () => void;
  changes: ReturnType<typeof useProviderChanges>;
  open: boolean;
  onToggle: () => void;
  onLeaving: () => void;
}) {
  const { room, provider, cli, changes, open } = props;
  const { busy, run } = changes;
  const [draft, setDraft] = useState(EMPTY_DRAFT);
  const cliMissing = Boolean(cli && !cli.path);
  // A General room has no project folder: its agents work in the room's scratch folder.
  const canWork = Boolean(room.folder) || Boolean(room.general);
  // An untouched draft names the first listed model, so the agent never starts on an unnamed default.
  const { model, effort } = resolveAgentModel(provider.id, cli?.models, draft.selection);

  function toggleLabel(id: number) {
    setDraft((cur) => ({
      ...cur,
      labelIds: cur.labelIds.includes(id) ? cur.labelIds.filter((item) => item !== id) : [...cur.labelIds, id],
    }));
  }

  return (
    <ProviderItem
      app={provider.app}
      name={provider.title}
      summary="Not in this room"
      missing
      open={open}
      onToggle={props.onToggle}
      status={!open && <span className="prov-add">{Icon.plus(12)}Add</span>}
    >
      <LabelPicker
        compact
        allLabels={props.allLabels}
        selectedIds={draft.labelIds}
        providerName={provider.title}
        disabled={busy}
        onToggle={toggleLabel}
        onLabelCreated={(label) =>
          setDraft((cur) => (cur.labelIds.includes(label.id) ? cur : { ...cur, labelIds: [...cur.labelIds, label.id] }))
        }
      />

      {cli?.path && (
        <ModelEffortControls
          compact
          provider={provider.id}
          model={model}
          effort={effort}
          cli={cli}
          refreshing={props.refreshing}
          disabled={busy}
          onRefresh={props.onRefreshModels}
          onChange={(model, effort) => setDraft((cur) => ({ ...cur, selection: { model, effort } }))}
        />
      )}

      {cliMissing && <p className="xs err">{provider.missingMessage}</p>}
      {!canWork && <p className="xs err">This room has no project folder, so agents can&apos;t work here.</p>}

      <div className="prov-actions">
        <span className="grow" />
        <button type="button" className="btn-sm"
          onClick={(e) => {
            focusRow(e.currentTarget);
            setDraft(EMPTY_DRAFT);
            props.onToggle();
          }}>
          Cancel
        </button>
        <button
          type="button"
          className="pri-sm"
          disabled={busy || cliMissing || !canWork}
          onClick={() => {
            props.onLeaving();
            run(() => hub.launchLabelsAgent(room.code, provider.id, draft.labelIds, model, effort));
          }}
        >
          Add {provider.title}
        </button>
      </div>
    </ProviderItem>
  );
}
