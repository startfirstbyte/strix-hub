import { useCallback, useEffect, useId, useRef, useState } from "react";
import {
  EFFORTS,
  hub,
  type CliInfo,
  type Label,
  type Member,
  type Provider,
  type RoomInfo,
} from "../../lib/api";
import { Icon } from "../../lib/icons";
import LabelPicker from "../workspace/LabelPicker";

const MODELS_KEY = "strix.models.v2";

interface ProviderMeta {
  id: Provider;
  app: "claude_code" | "antigravity";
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
    return { claude: raw?.claude, antigravity: raw?.antigravity };
  } catch {
    return { claude: undefined, antigravity: undefined };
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

function ModelEffortControls(props: {
  provider: Provider;
  model: string | null;
  effort: string | null;
  cli: CliInfo | undefined;
  refreshing: boolean;
  disabled: boolean;
  onRefresh: () => void;
  onChange: (nextModel: string | null, nextEffort: string | null) => void;
}) {
  const selectId = useId();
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
        gridTemplateColumns: "64px minmax(0, 1fr)",
        alignItems: "center",
        rowGap: 10,
        columnGap: 12,
      }}
    >
      <label className="small muted" htmlFor={selectId}>
        Model
      </label>
      <div className="row" style={{ gap: 6 }}>
        <select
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
        </select>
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
      ) : props.provider === "antigravity" ? (
        // agy chọn mức qua tên model; không có biến thể thì không có gì để chỉnh.
        <span className="small muted">Set by the model</span>
      ) : (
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
