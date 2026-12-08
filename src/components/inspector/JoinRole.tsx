import { useEffect, useState } from "react";
import { hub, isMasterRole, type Member, type Role } from "../../lib/api";

/** Popup nhỏ khi một agent vừa vào phòng mà chưa có vai. */
export default function JoinRole({ member, hasMaster, onDone }: { member: Member; hasMaster: boolean; onDone: () => void }) {
  const [roles, setRoles] = useState<Role[]>([]);
  const [error, setError] = useState<string | null>(null);
  useEffect(() => { hub.roles().then(setRoles).catch((e) => setError(String(e))); }, []);

  async function pick(role: string | null) {
    try {
      await hub.setRole(member.id, role);
      onDone();
    } catch (e) {
      setError(String(e));
    }
  }

  return (
    <div className="dialog" role="dialog" aria-labelledby="jr"
      style={{ position: "fixed", right: 24, bottom: 96, width: 340, zIndex: 15, boxShadow: "0 12px 32px rgba(31,43,40,.2)", border: "1px solid var(--line)" }}>
      <h2 id="jr" style={{ fontSize: 16 }}>{member.label} joined</h2>
      <p className="small muted" style={{ margin: 0 }}>Choose its role.</p>
      <div className="row" style={{ flexWrap: "wrap", gap: 6 }}>
        {roles.map((r) => {
          const taken = hasMaster && isMasterRole(r);
          return (
            <button key={r.id} className="btn" style={{ background: "var(--sunk)", opacity: taken ? 0.5 : 1 }} disabled={taken}
              title={taken ? "This room already has a Master" : undefined} onClick={() => void pick(r.name)}>{r.name}</button>
          );
        })}
        <button className="btn" onClick={() => void pick(null)}>Observer</button>
        <span className="grow" />
        <button className="btn small" onClick={() => void hub.remove(member.id).then(onDone)}>Remove</button>
      </div>
      {error && <p className="small err" style={{ margin: 0 }}>{error}</p>}
    </div>
  );
}
