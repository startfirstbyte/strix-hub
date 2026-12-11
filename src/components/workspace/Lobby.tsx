import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { open } from "@tauri-apps/plugin-dialog";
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
import LabelPicker from "./LabelPicker";

const RECENT_KEY = "strix.recentFolders";

interface ProviderMeta {
  id: Provider;
  title: string;
  subtitle: string;
  dotClass: string;
  missingMessage: string;
}

const PROVIDERS: ProviderMeta[] = [
  {
    id: "claude",
    title: "Claude",
    subtitle: "Claude Code",
    dotClass: "c-claude",
    missingMessage: "Claude Code is not installed on this computer.",
  },
  {
    id: "antigravity",
    title: "Antigravity",
    subtitle: "agy",
    dotClass: "c-agy",
    missingMessage: "Antigravity CLI (agy) is not installed on this computer.",
  },
  {
    id: "codex",
    subtitle: "Codex CLI",
    title: "Codex",
    dotClass: "c-codex",
    missingMessage: "Codex CLI is not installed on this computer.",
  },
];

interface ProviderState {
  provider: Provider;
  enabled: boolean;
  master: boolean;
  label_ids: number[];
  model: string | null;
  effort: string | null;
}

function recentFolders(): string[] {
  try {
    const parsed = JSON.parse(localStorage.getItem(RECENT_KEY) ?? "[]");
    return Array.isArray(parsed)
      ? parsed.filter((x): x is string => typeof x === "string" && x.trim().length > 0)
      : [];
  } catch {
    return [];
  }
}

function remember(folder: string) {
  try {
    const next = [folder, ...recentFolders().filter((f) => f !== folder)].slice(0, 6);
    localStorage.setItem(RECENT_KEY, JSON.stringify(next));
  } catch {
    /* browser memory may not be used; ignore */
  }
}

function folderName(folder: string): string {
  return folder.split(/[\\/]/).filter(Boolean).pop() ?? folder;
}

function buildInitialProviders(
  defaults: RoomDefaults,
  clis: Record<Provider, CliInfo | undefined>,
): ProviderState[] {
  const byId = new Map(defaults.providers.map((p) => [p.provider, p]));
  const rows: ProviderState[] = PROVIDERS.map(({ id }) => {
    const def = byId.get(id);
    const cli = clis[id];
    const missing = Boolean(cli && !cli.path);
    const enabled = missing ? false : (def?.enabled ?? true);
    return {
      provider: id,
      enabled,
      master: enabled && Boolean(def?.master),
      label_ids: [...(def?.label_ids ?? [])],
      model: def?.model ?? null,
      effort: def?.effort ?? null,
    };
  });

  // Make sure a provider is enabled as Master (if at least one provider is enabled).
  let hasMaster = false;
  for (const row of rows) {
    if (row.enabled && row.master && !hasMaster) {
      hasMaster = true;
    } else {
      row.master = false;
    }
  }
  if (!hasMaster) {
    const firstEnabled = rows.find((r) => r.enabled);
    if (firstEnabled) firstEnabled.master = true;
  }
  return rows;
}

export default function Lobby({ onCreated }: { onCreated: (r: RoomInfo) => void }) {
  const [folder, setFolder] = useState<string | null>(() => recentFolders()[0] ?? null);
  const [menu, setMenu] = useState(false);
  const [query, setQuery] = useState("");
  const folderWrap = useRef<HTMLDivElement>(null);
  const trigger = useRef<HTMLButtonElement>(null);

  const [defaults, setDefaults] = useState<RoomDefaults | null>(null);
  const [allLabels, setAllLabels] = useState<Label[]>([]);
  const [clis, setClis] = useState<Record<Provider, CliInfo | undefined>>({
    claude: undefined,
    codex: undefined, antigravity: undefined,
  });
  const [providers, setProviders] = useState<ProviderState[]>([]);
  const [loading, setLoading] = useState(true);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const aliveRef = useRef(true);

  useEffect(() => {
    aliveRef.current = true;
    return () => {
      aliveRef.current = false;
    };
  }, []);

  const load = useCallback(async () => {
    setLoading(true);
    setLoadError(null);
    try {
      const [defs, labs, cliList] = await Promise.all([
        hub.roomDefaults(),
        hub.labels(),
        hub.providers(),
      ]);
      if (!aliveRef.current) return;
      const cliMap: Record<Provider, CliInfo | undefined> = {
        claude: cliList.find((c) => c.provider === "claude"),
        codex: cliList.find((c) => c.provider === "codex"),
        antigravity: cliList.find((c) => c.provider === "antigravity"),
      };
      setDefaults(defs);
      setAllLabels(labs);
      setClis(cliMap);
      setProviders(buildInitialProviders(defs, cliMap));
    } catch (e) {
      if (!aliveRef.current) return;
      setLoadError(String(e));
    } finally {
      if (aliveRef.current) setLoading(false);
    }
  }, []);

  useEffect(() => {
    void load();
  }, [load]);

  useEffect(() => {
    if (!menu) return;
    function onMouseDown(e: MouseEvent) {
      if (folderWrap.current && !folderWrap.current.contains(e.target as Node)) {
        setMenu(false);
      }
    }
    document.addEventListener("mousedown", onMouseDown);
    return () => document.removeEventListener("mousedown", onMouseDown);
  }, [menu]);

  function closeMenu() {
    setMenu(false);
    trigger.current?.focus();
  }

  function choose(f: string) {
    setFolder(f);
    closeMenu();
  }

  async function pick() {
    setMenu(false);
    try {
      const dir = await open({ directory: true, multiple: false, title: "Choose the project folder" });
      if (typeof dir === "string") setFolder(dir);
    } catch (e) {
      setError(String(e));
    }
  }

  function toggleProvider(target: Provider) {
    const cli = clis[target];
    if (cli && !cli.path) return;
    setProviders((prev) => {
      const current = prev.find((p) => p.provider === target);
      if (!current) return prev;
      const nextEnabled = !current.enabled;

      if (!nextEnabled) {
        // Turn off the retaining provider and transfer Master to the remaining provider if it's on.
        const wasMaster = current.master;
        const otherEnabled = prev.find((p) => p.provider !== target && p.enabled);
        return prev.map((p) => {
          if (p.provider === target) return { ...p, enabled: false, master: false };
          if (wasMaster && otherEnabled && p.provider === otherEnabled.provider) {
            return { ...p, master: true };
          }
          return p;
        });
      }

      const hasMaster = prev.some((p) => p.enabled && p.master);
      return prev.map((p) =>
        p.provider === target
          ? { ...p, enabled: true, master: hasMaster ? p.master : true }
          : p,
      );
    });
  }

  function makeMaster(target: Provider) {
    setProviders((prev) => {
      const targetRow = prev.find((p) => p.provider === target);
      if (!targetRow || !targetRow.enabled) return prev;
      return prev.map((p) => ({ ...p, master: p.provider === target }));
    });
  }

  function toggleLabel(target: Provider, labelId: number) {
    setProviders((prev) =>
      prev.map((p) => {
        if (p.provider !== target) return p;
        const exists = p.label_ids.includes(labelId);
        return {
          ...p,
          label_ids: exists
            ? p.label_ids.filter((id) => id !== labelId)
            : [...p.label_ids, labelId],
        };
      }),
    );
  }

  function handleLabelCreated(target: Provider, label: Label) {
    setAllLabels((prev) => (prev.some((l) => l.id === label.id) ? prev : [...prev, label]));
    setProviders((prev) =>
      prev.map((p) =>
        p.provider === target && !p.label_ids.includes(label.id)
          ? { ...p, label_ids: [...p.label_ids, label.id] }
          : p,
      ),
    );
  }

  const enabledProviders = useMemo(
    () => providers.filter((p) => p.enabled),
    [providers],
  );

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
      master: p.master,
      label_ids: p.label_ids,
      model: p.model ?? null,
      effort: p.effort ?? null,
    }));
    try {
      const room = await hub.createLabelsRoom(cleanFolder, payload);
      remember(cleanFolder);
      onCreated(room);
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  }

  const recent = menu ? recentFolders() : [];
  // The name of the folder is part of the path, so the path filter is a joint.
  const q = query.trim().toLowerCase();
  const matches = recent.filter((f) => f.toLowerCase().includes(q));
  const cleanFolder = folder?.trim() || null;

  return (
    <section className="lobby">
      <div className="new-room-form">
        <h1>New room</h1>

        <div>
          <div className="legend">Project folder</div>
          <div ref={folderWrap} style={{ position: "relative" }}>
            <button
              ref={trigger}
              type="button"
              className="folder-btn"
              aria-haspopup="dialog"
              aria-expanded={menu}
              disabled={busy}
              onClick={() => {
                setQuery("");
                setMenu(!menu);
              }}
            >
              {Icon.folder(20)}
              {cleanFolder ? (
                <>
                  <span style={{ fontWeight: 500 }}>{folderName(cleanFolder)}</span>
                  <span className="mono muted grow cut">{cleanFolder}</span>
                  <span className="small muted">Change</span>
                </>
              ) : (
                <>
                  <span className="muted grow">Choose a project folder…</span>
                  <span className="small muted">Browse</span>
                </>
              )}
            </button>
            {menu && (
              <div
                className="menu"
                role="dialog"
                aria-label="Project folder"
                style={{ width: 320, top: 50 }}
                onKeyDown={(e) => {
                  if (e.key === "Escape") {
                    e.preventDefault();
                    closeMenu();
                  }
                }}
              >
                <input
                  className="field"
                  type="text"
                  autoFocus
                  aria-label="Search recent folders"
                  placeholder="Search recent folders"
                  style={{ padding: "6px 10px", marginBottom: 4 }}
                  value={query}
                  onChange={(e) => setQuery(e.target.value)}
                  onKeyDown={(e) => {
                    // Enter when the typewriter is typing uncalculated is to select the folder.
                    if (e.key !== "Enter" || e.nativeEvent.isComposing) return;
                    e.preventDefault();
                    if (matches[0]) choose(matches[0]);
                  }}
                />
                {matches.map((f, i) => (
                  <button
                    key={f}
                    type="button"
                    className="btn"
                    title={f}
                    style={q && i === 0 ? { background: "var(--sunk)" } : undefined}
                    onClick={() => choose(f)}
                  >
                    <span className="grow" style={{ textAlign: "left", overflow: "hidden", textOverflow: "ellipsis" }}>
                      {folderName(f)}
                    </span>
                    {f === cleanFolder && Icon.check(16)}
                  </button>
                ))}
                {matches.length === 0 && (
                  <p className="small muted" role="status" style={{ padding: "6px 12px", margin: 0 }}>
                    {recent.length === 0 ? "No recent folders yet." : "No recent folder matches."}
                  </p>
                )}
                <button type="button" className="btn" onClick={() => void pick()}>
                  Open folder…
                </button>
              </div>
            )}
          </div>
          {!cleanFolder && (
            <p className="small muted" style={{ margin: "6px 0 0" }}>
              Choose a project folder to open a room.
            </p>
          )}
        </div>

        <div>
          <div className="legend-row">
            <div className="legend">Who does what</div>
            {defaults?.from_room && (
              <span className="small muted">From your last room: {defaults.from_room.name}</span>
            )}
          </div>

          {loading ? (
            <div className="providers-card">
              <div className="prov-row">
                <p className="small muted" role="status" style={{ margin: 0 }}>
                  Loading providers and labels…
                </p>
              </div>
            </div>
          ) : loadError ? (
            <div className="providers-card">
              <div className="prov-row">
                <p className="small err" role="alert" style={{ margin: 0 }}>
                  {loadError}
                </p>
                <div>
                  <button type="button" className="btn small" onClick={() => void load()}>
                    Retry
                  </button>
                </div>
              </div>
            </div>
          ) : (
            <div className="providers-card">
              {PROVIDERS.map((meta) => {
                const state = providers.find((p) => p.provider === meta.id) ?? {
                  provider: meta.id,
                  enabled: false,
                  master: false,
                  label_ids: [],
                  model: null,
                  effort: null,
                };
                const cli = clis[meta.id];
                const missing = Boolean(cli && !cli.path);
                const enabled = !missing && state.enabled;
                const isMaster = enabled && state.master;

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
                        onClick={() => toggleProvider(meta.id)}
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
                          onClick={() => makeMaster(meta.id)}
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
                      selectedIds={state.label_ids}
                      providerName={meta.title}
                      disabled={!enabled || busy}
                      onToggle={(id) => toggleLabel(meta.id, id)}
                      onLabelCreated={(label) => handleLabelCreated(meta.id, label)}
                    />
                  </div>
                );
              })}
            </div>
          )}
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
