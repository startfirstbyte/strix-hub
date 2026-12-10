import { useEffect, useState } from "react";
import { hub, isMasterRole, type CliInfo, type Provider, type Role, type RoomInfo } from "../../lib/api";
import { Icon } from "../../lib/icons";
import ModelEffortControls from "./ModelEffortControls";

const MODELS_KEY = "strix.models.v2";

/** Danh sách model lưu tạm trong máy; nút làm mới đọc lại từ CLI. */
function cachedModels(): Record<Provider, CliInfo | undefined> {
  try {
    const raw = JSON.parse(localStorage.getItem(MODELS_KEY) ?? "{}") as Partial<Record<Provider, CliInfo>>;
    return { claude: raw?.claude, codex: raw?.codex, antigravity: raw?.antigravity };
  } catch {
    return { claude: undefined, codex: undefined, antigravity: undefined };
  }
}

/** Popup Add agent: nhà cung cấp, vai, model, effort. Strix tự mở và chạy agent. */
export default function AddAgent({ room, hasMaster, onClose, onAdded }: { room: RoomInfo; hasMaster: boolean; onClose: () => void; onAdded: () => void }) {
  const [provider, setProvider] = useState<Provider>("claude");
  const [roles, setRoles] = useState<Role[]>([]);
  const [role, setRole] = useState("");
  const [clis, setClis] = useState<Record<Provider, CliInfo | undefined>>(cachedModels());
  const [model, setModel] = useState("");
  const [effort, setEffort] = useState("high");
  const [busy, setBusy] = useState(false);
  const [refreshing, setRefreshing] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [invite, setInvite] = useState(false);

  async function refresh(force = false) {
    setRefreshing(true);
    try {
      const list = await hub.providers(force);
      const next: Record<Provider, CliInfo | undefined> = {
        claude: list.find((c) => c.provider === "claude"),
        codex: list.find((c) => c.provider === "codex"),
        antigravity: list.find((c) => c.provider === "antigravity"),
      };
      setClis(next);
      try { localStorage.setItem(MODELS_KEY, JSON.stringify(next)); } catch { /* bỏ qua */ }
    } catch (e) {
      setError(String(e));
    } finally {
      setRefreshing(false);
    }
  }

  useEffect(() => {
    hub.roles().then((rs) => {
      setRoles(rs);
      // Phòng chưa có Master thì chọn sẵn Master, có rồi thì chọn Coder.
      const first = (hasMaster ? undefined : rs.find(isMasterRole)) ?? rs.find((r) => r.name === "Coder") ?? rs.find((r) => !isMasterRole(r));
      setRole(first?.name ?? "");
    }).catch((e) => setError(String(e)));
    void refresh();
  }, []);

  const cli = clis[provider];
  const models = cli?.models ?? [];
  useEffect(() => {
    const first = models[0] ?? "";
    setModel(provider === "codex" && first === "default" ? "" : first);
    // Model đã mang mức effort trong tên (agy: `...-high`) thì không gửi effort riêng.
    setEffort(/-(low|medium|high|xhigh|max)$/.test(first) ? "" : "high");
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [provider, cli?.models?.join(",")]);

  async function add() {
    setBusy(true);
    setError(null);
    try {
      await hub.launchAgent(room.code, provider, role, model || null, effort || null);
      onAdded();
      onClose();
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  }

  const missing = cli && !cli.path;
  const grid = { display: "grid", gridTemplateColumns: "80px minmax(0, 1fr)", alignItems: "center", rowGap: 12, columnGap: 12 } as const;

  return (
    <div className="scrim" onClick={onClose}>
      <div className="dialog" role="dialog" aria-labelledby="aa" onClick={(e) => e.stopPropagation()} style={{ maxWidth: 460 }}>
        <div className="row"><h2 id="aa">Add agent</h2><button className="btn icon-btn" aria-label="Close" onClick={onClose}>{Icon.x()}</button></div>
        {!invite ? (
          <>
            <div style={grid}>
              <span className="small muted">Provider</span>
              <div className="seg" role="group" aria-label="Provider">
                <button aria-pressed={provider === "claude"} onClick={() => setProvider("claude")}>Claude</button>
                <button aria-pressed={provider === "codex"} onClick={() => setProvider("codex")}>Codex</button>
                <button aria-pressed={provider === "antigravity"} onClick={() => setProvider("antigravity")}>Antigravity</button>
              </div>
              <label className="small muted" htmlFor="aa-role">Role</label>
              <select id="aa-role" className="field" style={{ padding: "8px 10px" }} value={role} onChange={(e) => setRole(e.target.value)}>
                {roles.map((r) => (
                  <option key={r.id} value={r.name} disabled={hasMaster && isMasterRole(r)}>
                    {hasMaster && isMasterRole(r) ? `${r.name} (already in this room)` : r.name}
                  </option>
                ))}
              </select>
            </div>
            <ModelEffortControls
              provider={provider}
              model={model || null}
              effort={effort || null}
              cli={cli}
              refreshing={refreshing}
              disabled={busy}
              labelWidth={80}
              onRefresh={() => void refresh(true)}
              onChange={(m, e) => {
                setModel(m ?? "");
                setEffort(e ?? "");
              }}
            />
            {missing && <p className="small err" style={{ margin: 0 }}>{provider === "codex" ? "Codex CLI is not installed on this computer." : provider === "claude" ? "Claude Code is not installed on this computer." : "Antigravity CLI (agy) is not installed on this computer."}</p>}
            {!room.folder && <p className="small err" style={{ margin: 0 }}>This room has no project folder, so agents can't work here.</p>}
            {error && <p className="small err" style={{ margin: 0 }}>{error}</p>}
            <div className="row">
              <button className="btn small" onClick={() => setInvite(true)}>Invite a session instead</button>
              <span className="grow" />
              <button className="pri" disabled={busy || !!missing || !room.folder || !role} onClick={() => void add()}>Add</button>
            </div>
          </>
        ) : (
          <>
            <p className="small muted" style={{ margin: 0 }}>Open a Claude Code or Antigravity session in the project folder and paste this. The agent joins and waits for a role.</p>
            <div className="snippet"><pre>{room.invite_text}</pre></div>
            <div className="row">
              <button className="btn small" onClick={() => setInvite(false)}>Back</button>
              <span className="grow" />
              <button className="pri" onClick={() => void navigator.clipboard.writeText(room.invite_text)}>Copy invite</button>
            </div>
          </>
        )}
      </div>
    </div>
  );
}
