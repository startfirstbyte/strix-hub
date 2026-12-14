import type { Handoff } from "../../../lib/api";

export default function HandoffCard({ handoff: h, busy, onDecide }: {
  handoff: Handoff;
  busy: boolean;
  onDecide: (id: number, approve: boolean) => Promise<void>;
}) {
  return (
    <div className="strip">
      <div><b>{h.from ?? "An agent"}</b> wants to hand off to <b>{h.to_role}</b>: {h.brief}</div>
      <div className="row">
        <button className="pri" disabled={busy} onClick={() => void onDecide(h.id, true)}>Hand off</button>
        <button className="btn" disabled={busy} onClick={() => void onDecide(h.id, false)}>Don't hand off</button>
      </div>
    </div>
  );
}
