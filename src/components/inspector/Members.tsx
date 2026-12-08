import { useEffect, useState } from "react";
import { hub, isMasterRole, roleColor, type Env, type Member, type Role } from "../../lib/api";
import { Icon } from "../../lib/icons";

const STATUS: Record<string, string> = {
  waiting_role: "Waiting for a role",
  waiting: "Listening",
  working: "Working",
  offline: "Disconnected",
  removed: "Left",
};

/** Agent Strix mở ngủ giữa các lượt (không có tiến trình); phiên nghe thì đang lắng nghe. */
function statusText(m: Member): string {
  if (m.asleep) return "Asleep after 15 idle minutes. You can close its window; messages are held";
  if (m.launched && m.status === "waiting") return "Asleep until a message wakes it";
  return STATUS[m.status] ?? m.status;
}

export default function Members(props: { code: string; members: Member[]; env: Env | null; onClose: () => void; onChanged: () => void }) {
  // Lời nhắn để dán vào một phiên: thay bằng phiên mới, hoặc cho phiên cửa sổ vào lại.
  const [invite, setInvite] = useState<{ text: string; rejoin: boolean } | null>(null);
  const [roles, setRoles] = useState<Role[]>([]);
  // Thành viên có yêu cầu quyền đang chờ: lấy một lần khi mở hộp thoại.
  const [waiting, setWaiting] = useState<Set<number>>(new Set());
  useEffect(() => { hub.roles().then(setRoles).catch(() => undefined); }, []);
  useEffect(() => {
    hub.permissions(props.code)
      .then((ps) => setWaiting(new Set(ps.filter((p) => p.status === "pending").map((p) => p.member_id))))
      .catch(() => undefined);
  }, [props.code]);
  const [error, setError] = useState<string | null>(null);
  const agents = props.members;
  const writer = agents.find((m) => m.writer);
  const branchOf = (id: number) => props.env?.members.find((m) => m.id === id)?.branch;

  async function run(f: () => Promise<unknown>) {
    setError(null);
    try {
      await f();
      props.onChanged();
    } catch (e) {
      setError(String(e));
    }
  }

  return (
    <div className="scrim" onClick={props.onClose}>
      <div className="dialog" style={{ maxWidth: 560 }} role="dialog" aria-labelledby="mt" onClick={(e) => e.stopPropagation()}>
        <div className="row"><h2 id="mt">Members</h2><button className="btn icon-btn" aria-label="Close" onClick={props.onClose}>{Icon.x()}</button></div>
        {agents.length === 0 && <p className="muted">No agents yet. Use Add agent to invite one.</p>}
        {agents.length > 0 && (
          <p className="small muted" style={{ margin: 0 }}>
            {writer
              ? <>Only <b>{writer.label}</b> edits project files; others read and propose. Claude agents Strix launched are blocked from other edits; Antigravity agents and agents joined from a window are only told. An agent mid-turn switches on its next turn.{" "}
                  <button className="btn" style={{ padding: "2px 8px" }} onClick={() => void run(() => hub.setWriter(props.code, null))}>Let everyone edit</button></>
              : "Every agent can edit files. Pick one writer with the pencil button to keep edits in one place."}
          </p>
        )}
        <ul className="list">
          {agents.map((m) => (
            <li key={m.id} className="row" style={{ alignItems: "flex-start", gap: 12 }}>
              <span style={{ width: 8, height: 8, borderRadius: "50%", marginTop: 9, background: m.status === "offline" || (m.wake_error && m.status !== "working") ? "var(--err)" : m.status === "working" ? "var(--accent)" : "var(--line)" }} />
              <div className="grow">
                <div><b style={{ color: roleColor(m.role) }}>{m.role ?? (m.observer ? "Observer" : "No role")}</b> <span className="muted">{m.label}</span></div>
                <div className="small muted">
                  {waiting.has(m.id) ? "Waiting for permission" : statusText(m)}{branchOf(m.id) ? `, on ${branchOf(m.id)}` : ""}
                  {m.launched && `, run by Strix${m.model ? `, ${m.model}` : ""}${m.effort ? `, ${m.effort}` : ""}`}
                </div>
                {m.wake_error && m.status !== "working" && (
                  <div className="small err" title={m.wake_error} style={{ overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>
                    Wake failed: {m.wake_error}. Strix retries after a short wait; Resume continues its session now, Restart starts a new one.
                  </div>
                )}
              </div>
              <select className="field" style={{ width: 140, padding: "6px 10px" }} aria-label={`Role for ${m.label}`}
                value={m.role ?? (m.observer ? "__observer" : "")}
                onChange={(e) => void run(() => hub.setRole(m.id, e.target.value === "__observer" ? null : e.target.value))}>
                {!m.role && !m.observer && <option value="">Choose role</option>}
                {roles.map((r) => (
                  <option key={r.id} value={r.name} disabled={isMasterRole(r) && agents.some((a) => a.master && a.id !== m.id)}>{r.name}</option>
                ))}
                <option value="__observer">Observer</option>
              </select>
              {!m.observer && (
                <button className={m.writer ? "pri icon-btn" : "btn icon-btn"} aria-pressed={m.writer}
                  title={m.writer ? "Only this agent edits files" : "Make the only agent that edits files"}
                  aria-label={m.writer ? `${m.label} is the writer` : `Make ${m.label} the writer`}
                  onClick={() => void run(() => hub.setWriter(props.code, m.writer ? null : m.id))}>{Icon.edit(18)}</button>
              )}
              {(m.status === "offline" || m.asleep || (m.launched && m.wake_error && m.status !== "working")) && (
                <button className="btn icon-btn"
                  title={m.launched ? "Resume its last session now" : "Rejoin from its window with the same role"}
                  aria-label={`Resume ${m.label}`}
                  onClick={() => void run(async () => {
                    const r = await hub.resume(m.id);
                    setInvite(r.rejoin_text ? { text: r.rejoin_text, rejoin: true } : null);
                  })}>{Icon.play(18)}</button>
              )}
              {m.launched ? (
                <button className="btn icon-btn" title="Restart with a fresh session" aria-label={`Restart ${m.label}`}
                  onClick={() => void run(() => hub.restart(m.id))}>{Icon.refresh(18)}</button>
              ) : (
                <button className="btn icon-btn" title="Replace with a new session" aria-label={`Replace ${m.label}`}
                  onClick={() => void run(async () => setInvite({ text: (await hub.replace(m.id)).invite_text, rejoin: false }))}>{Icon.refresh(18)}</button>
              )}
              <button className="btn icon-btn" title="Remove from room" aria-label={`Remove ${m.label}`}
                onClick={() => void run(() => hub.remove(m.id))}>{Icon.x(18)}</button>
            </li>
          ))}
        </ul>
        {invite && (
          <div>
            <p className="small muted">
              {invite.rejoin
                ? "Paste this into the agent's old window (or a new one). It comes back as the same member, with its role and waiting messages."
                : "Paste this into the new session. It takes over the role; the old one leaves the room."}
            </p>
            <div className="snippet"><pre>{invite.text}</pre></div>
            <button className="btn" onClick={() => void navigator.clipboard.writeText(invite.text)}>{Icon.copy(18)}Copy</button>
          </div>
        )}
        {error && <p className="err small">{error}</p>}
      </div>
    </div>
  );
}
