import { useEffect, useState } from "react";
import { hub, isMasterRole, type Provider, type Role, type RoomInfo } from "../../lib/api";
import { Icon } from "../../lib/icons";
import { PROVIDERS } from "../../lib/providers";
import ModelEffortControls from "./ModelEffortControls";
import { useProviderCatalog } from "./useProviderCatalog";

/** Popup Add agent: supplier, role, model, effort. */
export default function AddAgent({ room, hasMaster, onClose, onAdded }: { room: RoomInfo; hasMaster: boolean; onClose: () => void; onAdded: () => void }) {
  const [provider, setProvider] = useState<Provider>("claude");
  const [roles, setRoles] = useState<Role[]>([]);
  const [selectedRole, setSelectedRole] = useState("");
  const { clis, refreshing, error: catalogError, refresh } = useProviderCatalog();
  const [model, setModel] = useState("");
  const [effort, setEffort] = useState("high");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    let active = true;
    void hub.roles().then((roles) => {
      if (active) setRoles(roles);
    }, (error) => {
      if (active) setError(String(error));
    });
    return () => { active = false; };
  }, []);

  const eligibleRoles = hasMaster ? roles.filter((role) => !isMasterRole(role)) : roles;
  const role = (eligibleRoles.find((role) => role.name === selectedRole)
    ?? eligibleRoles.find(isMasterRole)
    ?? eligibleRoles.find((role) => role.name === "Coder")
    ?? eligibleRoles[0])?.name ?? "";
  const cli = clis[provider];
  const firstModel = cli?.models[0] ?? "";
  useEffect(() => {
    setModel(provider === "codex" && firstModel === "default" ? "" : firstModel);
    // Model names with an effort suffix already carry the effort setting.
    setEffort(/-(low|medium|high|xhigh|max)$/.test(firstModel) ? "" : "high");
  }, [provider, firstModel]);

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
        <div style={grid}>
          <span className="small muted">Provider</span>
          <div className="seg" role="group" aria-label="Provider">
            <button aria-pressed={provider === "claude"} onClick={() => setProvider("claude")}>Claude</button>
            <button aria-pressed={provider === "codex"} onClick={() => setProvider("codex")}>Codex</button>
            <button aria-pressed={provider === "antigravity"} onClick={() => setProvider("antigravity")}>Antigravity</button>
          </div>
          <label className="small muted" htmlFor="aa-role">Role</label>
          <select id="aa-role" className="field" style={{ padding: "8px 10px" }} value={role} onChange={(e) => setSelectedRole(e.target.value)}>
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
        {missing && <p className="small err" style={{ margin: 0 }}>{PROVIDERS.find(({ id }) => id === provider)?.missingMessage}</p>}
        {!room.folder && <p className="small err" style={{ margin: 0 }}>This room has no project folder, so agents can't work here.</p>}
        {(error ?? catalogError) && <p className="small err" style={{ margin: 0 }}>{error ?? catalogError}</p>}
        <div className="row">
          <span className="grow" />
          <button className="pri" disabled={busy || !!missing || !room.folder || !role} onClick={() => void add()}>Add</button>
        </div>
      </div>
    </div>
  );
}
