import { useCallback, useEffect, useRef, useState } from "react";
import {
  hub,
  type CliInfo,
  type Label,
  type Member,
  type Provider,
  type RoomInfo,
} from "../../lib/api";
import { Icon } from "../../lib/icons";
import LabelPicker from "../workspace/LabelPicker";
import ModelEffortControls from "./ModelEffortControls";

const MODELS_KEY = "strix.models.v2";

interface ProviderMeta {
  id: Provider;
  app: "claude_code" | "antigravity" | "codex";
  title: string;
  dotClass: string;
  missingMessage: string;
}

const PROVIDERS: ProviderMeta[] = [
  {
    id: "claude",
    app: "claude_code",
    title: "Claude",
    dotClass: "c-claude",
    missingMessage: "Claude Code is not installed on this computer.",
  },
  {
    id: "antigravity",
    app: "antigravity",
    title: "Antigravity",
    dotClass: "c-agy",
    missingMessage: "Antigravity CLI (agy) is not installed on this computer.",
  },
  {
    id: "codex",
    app: "codex",
    title: "Codex",
    dotClass: "c-codex",
    missingMessage: "Codex CLI is not installed on this computer.",
  },
];

interface DraftConfig {
  labelIds: number[];
  model: string;
  effort: string;
  inviteOpen: boolean;
}

const EMPTY_DRAFT: DraftConfig = {
  labelIds: [],
  model: "",
  effort: "",
  inviteOpen: false,
};

function cachedModels(): Record<Provider, CliInfo | undefined> {
  try {
    const raw = JSON.parse(localStorage.getItem(MODELS_KEY) ?? "{}") as Partial<Record<Provider, CliInfo>>;
    return { claude: raw?.claude, codex: raw?.codex, antigravity: raw?.antigravity };
  } catch {
    return { claude: undefined, codex: undefined, antigravity: undefined };
  }
}

function memberStatus(
  m: Member,
  waitingPermissionIds?: Set<number>,
): { label: string; className: string; spinning?: boolean } {
  if (waitingPermissionIds?.has(m.id)) {
    return { label: "Needs you", className: "member-state ask" };
  }
  if (m.status === "working") {
    return { label: "Working", className: "member-state on", spinning: true };
  }
  if (m.wake_error) {
    return { label: "Wake failed", className: "member-state err" };
  }
  if (m.status === "offline") {
    return { label: "Offline", className: "member-state err" };
  }
  return { label: "Idle", className: "member-state" };
}

export default function ProvidersDialog(props: {
  room: RoomInfo;
  members: Member[];
  waitingPermissionIds?: Set<number>;
  onClose: () => void;
  onChanged: () => void;
}) {
  const { room, members, waitingPermissionIds, onClose, onChanged } = props;
  const [allLabels, setAllLabels] = useState<Label[]>([]);
  const [clis, setClis] = useState<Record<Provider, CliInfo | undefined>>(cachedModels);
  const [refreshing, setRefreshing] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [snippet, setSnippet] = useState<{
    provider: Provider;
    kind: "rejoin" | "replace";
    text: string;
  } | null>(null);
  const [drafts, setDrafts] = useState<Record<Provider, DraftConfig>>({
    claude: { ...EMPTY_DRAFT },
    antigravity: { ...EMPTY_DRAFT },
    codex: { ...EMPTY_DRAFT },
  });
  const [copiedKey, setCopiedKey] = useState<string | null>(null);

  const aliveRef = useRef(true);
  const copyTimerRef = useRef<number | undefined>(undefined);

  useEffect(() => {
    aliveRef.current = true;
    return () => {
      aliveRef.current = false;
      window.clearTimeout(copyTimerRef.current);
    };
  }, []);

  const refreshProviders = useCallback(async (force = false) => {
    setRefreshing(true);
    try {
      const list = await hub.providers(force);
      if (!aliveRef.current) return;
      const next: Record<Provider, CliInfo | undefined> = {
        claude: list.find((c) => c.provider === "claude"),
        codex: list.find((c) => c.provider === "codex"),
        antigravity: list.find((c) => c.provider === "antigravity"),
      };
      setClis(next);
      try {
        localStorage.setItem(MODELS_KEY, JSON.stringify(next));
      } catch {
        /* bộ nhớ trình duyệt có thể không dùng được; bỏ qua */
      }
    } catch (e) {
      if (!aliveRef.current) return;
      setError(String(e));
    } finally {
      if (aliveRef.current) setRefreshing(false);
    }
  }, []);

  useEffect(() => {
    hub
      .labels()
      .then((labs) => {
        if (aliveRef.current) setAllLabels(labs);
      })
      .catch((e) => {
        if (aliveRef.current) setError(String(e));
      });
    void refreshProviders(false);
  }, [refreshProviders]);

  async function run(fn: () => Promise<unknown>) {
    setBusy(true);
    setError(null);
    try {
      await fn();
      onChanged();
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  }

  async function copyText(text: string, key: string) {
    try {
      await navigator.clipboard.writeText(text);
      setCopiedKey(key);
      window.clearTimeout(copyTimerRef.current);
      copyTimerRef.current = window.setTimeout(() => setCopiedKey(null), 1500);
    } catch (e) {
      setError(String(e));
    }
  }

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
    setAllLabels((prev) => (prev.some((l) => l.id === label.id) ? prev : [...prev, label]));
    setDrafts((prev) => {
      const cur = prev[provider].labelIds;
      if (cur.includes(label.id)) return prev;
      return { ...prev, [provider]: { ...prev[provider], labelIds: [...cur, label.id] } };
    });
  }

  const cardStyle = {
    border: "1px solid var(--line)",
    borderRadius: 14,
    padding: "14px 16px 16px",
    display: "flex",
    flexDirection: "column",
    gap: 12,
  } as const;

  return (
    <div className="scrim" onClick={onClose}>
      <div
        className="dialog"
        role="dialog"
        aria-labelledby="providers-dialog-title"
        style={{ maxWidth: 640 }}
        onClick={(e) => e.stopPropagation()}
        onKeyDown={(e) => {
          if (e.key === "Escape" && !e.defaultPrevented) {
            e.preventDefault();
            onClose();
          }
        }}
      >
        <div className="row">
          <h2 id="providers-dialog-title">Providers</h2>
          <button type="button" className="btn icon-btn" aria-label="Close" onClick={onClose}>
            {Icon.x()}
          </button>
        </div>

        {PROVIDERS.map((meta) => {
          const m = members.find((item) => item.app === meta.app && item.status !== "removed");
          const cli = clis[meta.id];
          const cliMissing = Boolean(cli && !cli.path);
          const cliInstalled = Boolean(cli?.path);

          if (m) {
            const st = memberStatus(m, waitingPermissionIds);
            const currentLabelIds = m.labels.map((l) => l.id);
            const showResume =
              m.status === "offline" ||
              m.asleep ||
              (Boolean(m.wake_error) && m.status !== "working");

            return (
              <div key={meta.id} style={cardStyle} role="group" aria-label={meta.title}>
                <div className="prov-head">
                  <span className={`pdot ${meta.dotClass}`} aria-hidden="true" />
                  <span className="prov-name">{meta.title}</span>
                  <button
                    type="button"
                    role="radio"
                    className="master-pill"
                    aria-checked={m.master}
                    disabled={busy || m.observer}
                    onClick={() => {
                      if (!m.master) void run(() => hub.setMaster(room.code, m.id));
                    }}
                  >
                    {Icon.star(14, m.master)}
                    {m.master ? "Master" : "Make Master"}
                  </button>
                  {!m.launched && (
                    <span
                      className="small muted"
                      style={{
                        border: "1px solid var(--line)",
                        borderRadius: 999,
                        padding: "1px 8px",
                        fontSize: 12,
                      }}
                    >
                      Window session
                    </span>
                  )}
                  <span className="grow" />
                  <span className={`small ${st.className}`}>
                    {st.spinning && Icon.spinner(14)}
                    {st.label}
                  </span>
                </div>

                {m.wake_error && m.status !== "working" && (
                  <p className="small err" style={{ margin: 0 }}>
                    {m.wake_error}
                  </p>
                )}

                <LabelPicker
                  allLabels={allLabels}
                  selectedIds={currentLabelIds}
                  providerName={meta.title}
                  disabled={busy}
                  onToggle={(id) => {
                    const nextIds = currentLabelIds.includes(id)
                      ? currentLabelIds.filter((x) => x !== id)
                      : [...currentLabelIds, id];
                    void run(() => hub.updateMemberLabels(m.id, nextIds));
                  }}
                  onLabelCreated={(label) => {
                    setAllLabels((prev) =>
                      prev.some((l) => l.id === label.id) ? prev : [...prev, label],
                    );
                    const nextIds = currentLabelIds.includes(label.id)
                      ? currentLabelIds
                      : [...currentLabelIds, label.id];
                    void run(() => hub.updateMemberLabels(m.id, nextIds));
                  }}
                />

                {m.launched && (
                  <ModelEffortControls
                    provider={meta.id}
                    model={m.model}
                    commitModelOnBlur
                    effort={m.effort}
                    cli={cli}
                    refreshing={refreshing}
                    disabled={busy}
                    onRefresh={() => void refreshProviders(true)}
                    onChange={(nextModel, nextEffort) => {
                      if ((m.model ?? null) === nextModel && (m.effort ?? null) === nextEffort) return;
                      void run(() =>
                        hub.updateMemberLabels(m.id, currentLabelIds, nextModel, nextEffort),
                      );
                    }}
                  />
                )}

                <div className="row" style={{ flexWrap: "wrap" }}>
                  {showResume && (
                    <button
                      type="button"
                      className="btn small"
                      disabled={busy}
                      onClick={() =>
                        void run(async () => {
                          const res = await hub.resume(m.id);
                          setSnippet(
                            res.rejoin_text
                              ? { provider: meta.id, kind: "rejoin", text: res.rejoin_text }
                              : null,
                          );
                        })
                      }
                    >
                      {Icon.play(15)}
                      Resume
                    </button>
                  )}
                  {m.launched && (
                    <button
                      type="button"
                      className="btn small"
                      disabled={busy}
                      onClick={() =>
                        void run(async () => {
                          await hub.restart(m.id);
                          setSnippet((prev) => (prev?.provider === meta.id ? null : prev));
                        })
                      }
                    >
                      {Icon.refresh(15)}
                      Restart
                    </button>
                  )}
                  <button
                    type="button"
                    className="btn small"
                    disabled={busy}
                    onClick={() =>
                      void run(async () => {
                        const res = await hub.replace(m.id);
                        setSnippet({
                          provider: meta.id,
                          kind: "replace",
                          text: res.invite_text,
                        });
                      })
                    }
                  >
                    {Icon.link(15)}
                    Replace
                  </button>
                  <span className="grow" />
                  <button
                    type="button"
                    className="btn small err"
                    disabled={busy}
                    onClick={() =>
                      void run(async () => {
                        await hub.remove(m.id);
                        setSnippet((prev) => (prev?.provider === meta.id ? null : prev));
                      })
                    }
                  >
                    {Icon.x(15)}
                    Remove
                  </button>
                </div>

                {snippet?.provider === meta.id && (
                  <div style={{ display: "flex", flexDirection: "column", gap: 6 }}>
                    <p className="small muted" style={{ margin: 0 }}>
                      {snippet.kind === "rejoin"
                        ? "Paste this into the agent's window to rejoin with its labels and waiting messages."
                        : "Paste this into a new session to replace the current one."}
                    </p>
                    <div className="snippet">
                      <pre>{snippet.text}</pre>
                    </div>
                    <div className="row">
                      <button
                        type="button"
                        className="btn small"
                        onClick={() => void copyText(snippet.text, `snippet-${meta.id}`)}
                      >
                        {copiedKey === `snippet-${meta.id}` ? Icon.check(16) : Icon.copy(16)}
                        {copiedKey === `snippet-${meta.id}` ? "Copied" : "Copy"}
                      </button>
                      <button
                        type="button"
                        className="btn small"
                        onClick={() => setSnippet(null)}
                      >
                        Dismiss
                      </button>
                    </div>
                  </div>
                )}
              </div>
            );
          }

          const draft = drafts[meta.id];
          return (
            <div key={meta.id} style={cardStyle} role="group" aria-label={meta.title}>
              <div className="prov-head">
                <span className={`pdot ${meta.dotClass}`} aria-hidden="true" />
                <span className="prov-name">{meta.title}</span>
                <span className="small muted grow">{meta.title} is not in this room</span>
              </div>

              <LabelPicker
                allLabels={allLabels}
                selectedIds={draft.labelIds}
                providerName={meta.title}
                disabled={busy}
                onToggle={(id) => toggleDraftLabel(meta.id, id)}
                onLabelCreated={(label) => handleDraftLabelCreated(meta.id, label)}
              />

              {cliInstalled && (
                <ModelEffortControls
                  provider={meta.id}
                  model={draft.model || null}
                  effort={draft.effort || null}
                  cli={cli}
                  refreshing={refreshing}
                  disabled={busy}
                  onRefresh={() => void refreshProviders(true)}
                  onChange={(model, effort) =>
                    updateDraft(meta.id, { model: model ?? "", effort: effort ?? "" })
                  }
                />
              )}

              {cliMissing && (
                <p className="small err" style={{ margin: 0 }}>
                  {meta.missingMessage}
                </p>
              )}

              {!room.folder && (
                <p className="small err" style={{ margin: 0 }}>
                  This room has no project folder, so agents can't work here.
                </p>
              )}

              <div className="row" style={{ flexWrap: "wrap" }}>
                <button
                  type="button"
                  className="btn small"
                  aria-expanded={draft.inviteOpen}
                  onClick={() => updateDraft(meta.id, { inviteOpen: !draft.inviteOpen })}
                >
                  Invite a session
                </button>
                <span className="grow" />
                <button
                  type="button"
                  className="pri"
                  disabled={busy || cliMissing || !room.folder}
                  onClick={() =>
                    void run(async () => {
                      await hub.launchLabelsAgent(
                        room.code,
                        meta.id,
                        draft.labelIds,
                        draft.model || null,
                        draft.effort || null,
                      );
                      setDrafts((prev) => ({
                        ...prev,
                        [meta.id]: { ...EMPTY_DRAFT },
                      }));
                    })
                  }
                >
                  Add {meta.title}
                </button>
              </div>

              {draft.inviteOpen && (
                <div style={{ display: "flex", flexDirection: "column", gap: 6 }}>
                  <p className="small muted" style={{ margin: 0 }}>
                    Open a {meta.title} session in the project folder and paste this to join the room.
                  </p>
                  <div className="snippet">
                    <pre>{room.invite_text}</pre>
                  </div>
                  <div className="row">
                    <button
                      type="button"
                      className="btn small"
                      onClick={() => void copyText(room.invite_text, `invite-${meta.id}`)}
                    >
                      {copiedKey === `invite-${meta.id}` ? Icon.check(16) : Icon.copy(16)}
                      {copiedKey === `invite-${meta.id}` ? "Copied" : "Copy invite"}
                    </button>
                  </div>
                </div>
              )}
            </div>
          );
        })}

        {error && (
          <p className="small err" role="alert" style={{ margin: 0 }}>
            {error}
          </p>
        )}

        <div className="lobby-note small muted" style={{ alignItems: "center" }}>
          {Icon.edit(16)}
          <p>
            Only providers with <b>Code</b> may edit project files. Claude Code edits outside{" "}
            <span className="mono">.strix</span> are blocked; Antigravity is only told not to edit.
          </p>
        </div>
      </div>
    </div>
  );
}
