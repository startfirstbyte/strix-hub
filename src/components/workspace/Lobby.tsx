import { useEffect, useMemo, useState } from "react";
import { useQuery } from "@tanstack/react-query";
import {
  hub,
  type CliInfo,
  type Label,
  type NewRoomProvider,
  type Provider,
  type RoomDefaults,
  type RoomInfo,
} from "../../lib/api";
import { Icon } from "../../lib/icons";
import { indexProviders, PROVIDERS } from "../../lib/providers";
import { labelListOptions } from "../../stores/libraryQueries";
import { providerCatalogOptions } from "../../stores/providerCatalog";
import { resolveAgentModel } from "../inspector/agentModel";
import FolderPicker, { recentFolders, rememberFolder } from "./lobby/FolderPicker";
import ProviderConfigList, { type ProviderState } from "./lobby/ProviderConfigList";

const EMPTY_PROVIDERS = indexProviders([]);
const EMPTY_SELECTION: ProviderSelection = { providers: [], masterProviderId: null };

interface ProviderSelection {
  providers: ProviderState[];
  masterProviderId: Provider | null;
}

function resolveMaster(providers: ProviderState[], preferred: Provider | null): Provider | null {
  const selected = providers.find((provider) => provider.enabled && provider.provider === preferred);
  return (selected ?? providers.find((provider) => provider.enabled))?.provider ?? null;
}

function buildInitialProviders(
  defaults: RoomDefaults,
  clis: Record<Provider, CliInfo | undefined>,
): ProviderSelection {
  const byId = new Map(defaults.providers.map((p) => [p.provider, p]));
  const rows: ProviderState[] = PROVIDERS.map(({ id }) => {
    const def = byId.get(id);
    const cli = clis[id];
    const missing = Boolean(cli && !cli.path);
    const enabled = missing ? false : (def?.enabled ?? true);
    // A provider with nothing saved starts on its chosen model instead of an unnamed default.
    const saved = def?.model || def?.effort ? { model: def.model ?? null, effort: def.effort ?? null } : null;
    const { model, effort } = resolveAgentModel(id, cli?.models, saved);
    return { provider: id, enabled, label_ids: [...(def?.label_ids ?? [])], model, effort };
  });

  const preferred = rows.find((row) => row.enabled && byId.get(row.provider)?.master)?.provider ?? null;
  return { providers: rows, masterProviderId: resolveMaster(rows, preferred) };
}

export default function Lobby({ onCreated, request }: {
  onCreated: (r: RoomInfo) => void;
  /** The navigation that opened the Lobby. A new object with a folder selects that folder again. */
  request?: { folder?: string };
}) {
  const [folder, setFolder] = useState<string | null>(() => request?.folder ?? recentFolders()[0] ?? null);
  const [appliedRequest, setAppliedRequest] = useState(request);
  const [selection, setSelection] = useState<ProviderSelection | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  // Adjusted during render, so the provider draft survives a second project shortcut.
  if (request !== appliedRequest) {
    setAppliedRequest(request);
    if (request?.folder) setFolder(request.folder);
  }

  // The draft is built from data read for this visit, never from a previous visit's cache.
  const defaultsQuery = useQuery({
    queryKey: ["roomDefaults"],
    queryFn: hub.roomDefaults,
    retry: false,
    refetchOnMount: "always",
    refetchOnWindowFocus: false,
    refetchOnReconnect: false,
  });
  const catalogQuery = useQuery({
    ...providerCatalogOptions,
    refetchOnMount: "always",
    select: indexProviders,
  });
  const labelsQuery = useQuery({
    ...labelListOptions,
    retry: false,
    refetchOnMount: "always",
  });
  const queries = [defaultsQuery, catalogQuery, labelsQuery];
  const fresh = queries.every((query) => query.isFetchedAfterMount && query.isSuccess && !query.isFetching);

  const clis = catalogQuery.data ?? EMPTY_PROVIDERS;
  const allLabels = useMemo(() => labelsQuery.data ?? [], [labelsQuery.data]);
  // Once the draft exists, a failed background refetch must not replace the working form.
  const failed = selection === null ? queries.find((query) => query.isError && !query.isFetching) : undefined;
  const loadError = failed ? String(failed.error) : null;
  const loading = selection === null && !loadError;
  const defaults = selection ? defaultsQuery.data : null;

  // Initialize the form draft once when server state arrives; never overwrite user edits on refetch.
  useEffect(() => {
    if (selection !== null || !fresh || !defaultsQuery.data || !catalogQuery.data) return;
    // eslint-disable-next-line react-hooks/set-state-in-effect -- seeds the editable draft once from server data.
    setSelection(buildInitialProviders(defaultsQuery.data, catalogQuery.data));
  }, [selection, fresh, defaultsQuery.data, catalogQuery.data]);

  function retryLoad() {
    for (const query of queries) void query.refetch();
  }

  const { providers, masterProviderId } = selection ?? EMPTY_SELECTION;

  function toggleProvider(target: Provider) {
    const cli = clis[target];
    if (cli && !cli.path) return;
    setSelection((previous) => {
      if (!previous) return previous;
      const nextProviders = previous.providers.map((provider) =>
        provider.provider === target ? { ...provider, enabled: !provider.enabled } : provider,
      );
      const nextMaster = resolveMaster(nextProviders, previous.masterProviderId);
      return { providers: nextProviders, masterProviderId: nextMaster };
    });
  }

  function makeMaster(target: Provider) {
    setSelection((previous) =>
      previous && previous.providers.some((provider) => provider.provider === target && provider.enabled)
        ? { ...previous, masterProviderId: target }
        : previous,
    );
  }

  function updateLabels(target: Provider, update: (ids: number[]) => number[]) {
    setSelection((previous) =>
      previous
        ? {
            ...previous,
            providers: previous.providers.map((provider) =>
              provider.provider === target ? { ...provider, label_ids: update(provider.label_ids) } : provider,
            ),
          }
        : previous,
    );
  }

  function toggleLabel(target: Provider, labelId: number) {
    updateLabels(target, (ids) => (ids.includes(labelId) ? ids.filter((id) => id !== labelId) : [...ids, labelId]));
  }

  function handleLabelCreated(target: Provider, label: Label) {
    updateLabels(target, (ids) => (ids.includes(label.id) ? ids : [...ids, label.id]));
  }

  const enabledProviders = useMemo(() => providers.filter((p) => p.enabled), [providers]);

  const hasCodeWriter = useMemo(() => {
    const codeLabelIds = new Set(allLabels.filter((l) => l.writes_code).map((l) => l.id));
    return enabledProviders.some((p) => p.label_ids.some((id) => codeLabelIds.has(id)));
  }, [allLabels, enabledProviders]);

  async function create() {
    const cleanFolder = folder?.trim();
    if (!cleanFolder || enabledProviders.length === 0 || loading || loadError || busy) return;
    setBusy(true);
    setError(null);
    const payload: NewRoomProvider[] = enabledProviders.map((p) => ({
      provider: p.provider,
      master: p.provider === masterProviderId,
      label_ids: p.label_ids,
      model: p.model ?? null,
      effort: p.effort ?? null,
    }));
    try {
      const room = await hub.createLabelsRoom(cleanFolder, payload);
      rememberFolder(cleanFolder);
      onCreated(room);
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  }

  const cleanFolder = folder?.trim() || null;

  return (
    <section className="lobby">
      <div className="new-room-form">
        <h1>New room</h1>

        <FolderPicker folder={folder} busy={busy} onSelect={setFolder} onError={setError} />

        <div>
          <div className="legend-row">
            <div className="legend">Who does what</div>
            {defaults?.from_room && (
              <span className="small muted">From your last room: {defaults.from_room.name}</span>
            )}
          </div>

          <ProviderConfigList
            loading={loading}
            loadError={loadError}
            onRetry={retryLoad}
            providers={providers}
            clis={clis}
            masterProviderId={masterProviderId}
            allLabels={allLabels}
            busy={busy}
            onToggleProvider={toggleProvider}
            onMakeMaster={makeMaster}
            onToggleLabel={toggleLabel}
            onLabelCreated={handleLabelCreated}
          />
        </div>

        <div className="lobby-note">
          {Icon.edit(16)}
          <p>
            <b>Code means this provider may edit your code.</b> Without it, Claude Code's file edits outside{" "}
            <span className="mono">.strix</span> are blocked; Antigravity is only told not to edit. Shell
            commands are not blocked. The Master splits your message into tasks and gives each one to the
            matching label.
          </p>
        </div>

        {!loading && !loadError && enabledProviders.length === 0 && (
          <p className="small err" role="status" style={{ margin: 0 }}>
            Turn on at least one provider.
          </p>
        )}

        {!loading && !loadError && enabledProviders.length > 0 && !hasCodeWriter && (
          <p className="small" role="status" style={{ margin: 0, color: "var(--warn)" }}>
            No enabled provider has the Code label — no one will be able to edit project files.
          </p>
        )}

        {error && (
          <p className="small err" role="alert" style={{ margin: 0 }}>
            {error}
          </p>
        )}

        <div className="lobby-foot">
          <span className="small muted grow">Describe the work once you are in the room.</span>
          <button
            type="button"
            className="pri"
            disabled={loading || Boolean(loadError) || busy || !cleanFolder || enabledProviders.length === 0}
            onClick={() => void create()}
          >
            Open room
          </button>
        </div>
      </div>
    </section>
  );
}
