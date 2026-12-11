import { useState } from "react";
import { useMutation, useQuery } from "@tanstack/react-query";
import { hub, isMasterRole, type Provider, type RoomInfo } from "../../lib/api";
import { roleListOptions } from "../../stores/libraryQueries";
import { Icon } from "../../lib/icons";
import { PROVIDERS } from "../../lib/providers";
import { resolveAgentModel, type AgentModel } from "./agentModel";
import ModelEffortControls from "./ModelEffortControls";
import { useProviderCatalog } from "./useProviderCatalog";

/** Popup Add agent: supplier, role, model, effort. */
export default function AddAgent({ room, hasMaster, onClose, onAdded }: { room: RoomInfo; hasMaster: boolean; onClose: () => void; onAdded: () => void }) {
  const [provider, setProvider] = useState<Provider>("claude");
  const { data: roles = [], error: rolesError } = useQuery(roleListOptions);
  const [selectedRole, setSelectedRole] = useState("");
  const { clis, refreshing, error: catalogError, refresh } = useProviderCatalog();
  const [modelSelection, setModelSelection] = useState<AgentModel | null>(null);

  const eligibleRoles = hasMaster ? roles.filter((role) => !isMasterRole(role)) : roles;
  const role = (eligibleRoles.find((role) => role.name === selectedRole)
    ?? eligibleRoles.find(isMasterRole)
    ?? eligibleRoles.find((role) => role.name === "Coder")
    ?? eligibleRoles[0])?.name ?? "";
  const cli = clis[provider];
  const { model, effort } = resolveAgentModel(provider, cli?.models[0], modelSelection);

  function chooseProvider(next: Provider) {
    if (next === provider) return;
    setProvider(next);
    setModelSelection(null);
  }

  const launch = useMutation({
    mutationFn: ({ provider, role, model, effort }: AgentModel & { provider: Provider; role: string }) =>
      hub.launchAgent(room.code, provider, role, model, effort),
    onSuccess: () => {
      onAdded();
      onClose();
    },
  });
  const busy = launch.isPending;
  const error = launch.error ?? rolesError ?? catalogError;

  const missing = cli && !cli.path;
  const grid = { display: "grid", gridTemplateColumns: "80px minmax(0, 1fr)", alignItems: "center", rowGap: 12, columnGap: 12 } as const;

  return (
    <div className="scrim" onClick={onClose}>
      <div className="dialog" role="dialog" aria-labelledby="aa" onClick={(e) => e.stopPropagation()} style={{ maxWidth: 460 }}>
        <div className="row"><h2 id="aa">Add agent</h2><button className="btn icon-btn" aria-label="Close" onClick={onClose}>{Icon.x()}</button></div>
        <div style={grid}>
          <span className="small muted">Provider</span>
          <div className="seg" role="group" aria-label="Provider">
            <button aria-pressed={provider === "claude"} onClick={() => chooseProvider("claude")}>Claude</button>
            <button aria-pressed={provider === "codex"} onClick={() => chooseProvider("codex")}>Codex</button>
            <button aria-pressed={provider === "antigravity"} onClick={() => chooseProvider("antigravity")}>Antigravity</button>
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
          model={model}
          effort={effort}
          cli={cli}
          refreshing={refreshing}
          disabled={busy}
          labelWidth={80}
          onRefresh={() => void refresh(true)}
          onChange={(model, effort) => setModelSelection({ model, effort })}
        />
        {missing && <p className="small err" style={{ margin: 0 }}>{PROVIDERS.find(({ id }) => id === provider)?.missingMessage}</p>}
        {!room.folder && <p className="small err" style={{ margin: 0 }}>This room has no project folder, so agents can't work here.</p>}
        {error && <p className="small err" style={{ margin: 0 }}>{String(error)}</p>}
        <div className="row">
          <span className="grow" />
          <button className="pri" disabled={busy || !!missing || !room.folder || !role} onClick={() => launch.mutate({ provider, role, model, effort })}>Add</button>
        </div>
      </div>
    </div>
  );
}
