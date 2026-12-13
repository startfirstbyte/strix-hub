import { useEffect, useRef, useState } from "react";
import { useQuery } from "@tanstack/react-query";
import { hub, type Label, type Provider, type RoomInfo } from "../../lib/api";
import { PROVIDERS } from "../../lib/providers";
import { labelListOptions } from "../../stores/libraryQueries";
import LabelPicker from "../workspace/LabelPicker";
import ModelEffortControls from "./ModelEffortControls";
import { useProviderCatalog } from "./useProviderCatalog";
import type { useProviderChanges } from "./useProviderChanges";

interface DraftConfig {
  labelIds: number[];
  model: string;
  effort: string;
}

const EMPTY_DRAFT: DraftConfig = {
  labelIds: [],
  model: "",
  effort: "",
};

export default function AddProviderPopover(props: {
  room: RoomInfo;
  missingProviders: readonly (typeof PROVIDERS)[number][];
  changes: ReturnType<typeof useProviderChanges>;
  onClose: (returnFocus?: boolean | "providers") => void;
}) {
  const { room, missingProviders, changes, onClose } = props;
  const { busy, run } = changes;
  const { data: allLabels = [], error: labelsError } = useQuery(labelListOptions);
  const { clis, refreshing, error: catalogError, refresh } = useProviderCatalog();

  const [selectedProvider, setSelectedProvider] = useState<Provider>(
    () => missingProviders[0]?.id ?? "claude",
  );
  const [drafts, setDrafts] = useState<Record<Provider, DraftConfig>>({
    claude: { ...EMPTY_DRAFT },
    antigravity: { ...EMPTY_DRAFT },
    codex: { ...EMPTY_DRAFT },
  });
  const dialogRef = useRef<HTMLDivElement>(null);
  const activeProviderRef = useRef<HTMLButtonElement>(null);

  useEffect(() => {
    (activeProviderRef.current ?? dialogRef.current)?.focus();
  }, []);

  const chosen = missingProviders.find((p) => p.id === selectedProvider) ?? missingProviders[0];
  if (!chosen) return null;

  const draft = drafts[chosen.id];
  const cli = clis[chosen.id];
  const cliMissing = Boolean(cli && !cli.path);
  const cliInstalled = Boolean(cli?.path);
  const error = labelsError ?? catalogError;

  function updateDraft(provider: Provider, patch: Partial<DraftConfig>) {
    setDrafts((prev) => ({
      ...prev,
      [provider]: { ...prev[provider], ...patch },
    }));
  }

  function toggleDraftLabel(provider: Provider, labelId: number) {
    setDrafts((prev) => {
      const cur = prev[provider].labelIds;
      const next = cur.includes(labelId) ? cur.filter((id) => id !== labelId) : [...cur, labelId];
      return { ...prev, [provider]: { ...prev[provider], labelIds: next } };
    });
  }

  function handleDraftLabelCreated(provider: Provider, label: Label) {
    setDrafts((prev) => {
      const cur = prev[provider].labelIds;
      if (cur.includes(label.id)) return prev;
      return { ...prev, [provider]: { ...prev[provider], labelIds: [...cur, label.id] } };
    });
  }

  return (
    <>
      <div className="backdrop" onClick={() => onClose(false)} />
      <div
        ref={dialogRef}
        tabIndex={-1}
        className="prov-pop"
        role="dialog"
        aria-label="Add provider"
        onKeyDown={(e) => {
          if (e.key === "Escape" && !e.defaultPrevented) {
            e.preventDefault();
            onClose(true);
          }
        }}
      >
        <div className="prov-pop-head">
          <span className={`pdot-sm ${chosen.dotClass}`} aria-hidden="true" />
          <span className="prov-pop-title">
            {missingProviders.length === 1 ? `Add ${chosen.title}` : "Add provider"}
          </span>
        </div>

        {missingProviders.length > 1 && (
          <div className="prov-pop-sec">
            <div className="prov-pop-label">
              <span>Provider</span>
            </div>
            <div className="seg-sm" role="group" aria-label="Provider">
              {missingProviders.map((m) => (
                <button
                  key={m.id}
                  ref={m.id === chosen.id ? activeProviderRef : undefined}
                  type="button"
                  aria-pressed={m.id === chosen.id}
                  disabled={busy}
                  onClick={() => setSelectedProvider(m.id)}
                >
                  {m.title}
                </button>
              ))}
            </div>
          </div>
        )}

        <div className="prov-pop-sec">
          <div className="prov-pop-label">
            <span>Labels</span>
          </div>
          <LabelPicker
            compact
            key={chosen.id}
            allLabels={allLabels}
            selectedIds={draft.labelIds}
            providerName={chosen.title}
            disabled={busy}
            onToggle={(id) => toggleDraftLabel(chosen.id, id)}
            onLabelCreated={(label) => handleDraftLabelCreated(chosen.id, label)}
          />
        </div>

        {cliInstalled && (
          <ModelEffortControls
            compact
            provider={chosen.id}
            model={draft.model || null}
            effort={draft.effort || null}
            cli={cli}
            refreshing={refreshing}
            disabled={busy}
            onRefresh={() => void refresh(true)}
            onChange={(model, effort) =>
              updateDraft(chosen.id, { model: model ?? "", effort: effort ?? "" })
            }
          />
        )}

        {cliMissing && (
          <p className="xs err" style={{ margin: 0 }}>
            {chosen.missingMessage}
          </p>
        )}

        {!room.folder && (
          <p className="xs err" style={{ margin: 0 }}>
            This room has no project folder, so agents can&apos;t work here.
          </p>
        )}

        {error && (
          <p className="xs err" role="alert" style={{ margin: 0 }}>
            {String(error)}
          </p>
        )}
        {changes.error && (
          <p className="xs err" role="alert" style={{ margin: 0 }}>
            {changes.error}
          </p>
        )}
        {changes.retry && (
          <button type="button" className="btn-sm" onClick={changes.retry}>
            Reload room
          </button>
        )}

        <div className="prov-pop-foot">
          <span className="grow" />
          <button type="button" className="btn-sm" onClick={() => onClose(true)}>
            Cancel
          </button>
          <button
            type="button"
            className="pri-sm"
            disabled={busy || cliMissing || !room.folder}
            onClick={() =>
              run(async () => {
                await hub.launchLabelsAgent(
                  room.code,
                  chosen.id,
                  draft.labelIds,
                  draft.model || null,
                  draft.effort || null,
                );
                setDrafts((prev) => ({
                  ...prev,
                  [chosen.id]: { ...EMPTY_DRAFT },
                }));
                onClose(missingProviders.length === 1 ? "providers" : true);
              })
            }
          >
            Add {chosen.title}
          </button>
        </div>
      </div>
    </>
  );
}
