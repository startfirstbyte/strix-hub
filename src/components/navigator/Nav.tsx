import type { View } from "../../App";
import type { RoomInfo } from "../../lib/api";
import { Icon } from "../../lib/icons";

function Owl() {
  return (
    <svg width="28" height="28" viewBox="0 0 1024 1024" aria-hidden="true">
      <rect width="1024" height="1024" rx="224" fill="var(--accent)" />
      <path d="M300 300 L360 180 L420 300 Z M724 300 L664 180 L604 300 Z" fill="var(--surface)" />
      <path d="M262 420 C262 300 380 250 512 250 C644 250 762 300 762 420 L762 640 C762 780 650 860 512 860 C374 860 262 780 262 640 Z" fill="var(--surface)" />
      <circle cx="410" cy="470" r="62" fill="var(--ink)" />
      <circle cx="614" cy="470" r="62" fill="var(--ink)" />
      <path d="M512 520 L478 580 L512 640 L546 580 Z" fill="#C9A15A" />
    </svg>
  );
}

export default function Nav(props: {
  rooms: RoomInfo[];
  error: string | null;
  view: View;
  onView: (v: View) => void;
}) {
  const { rooms, view, onView } = props;
  return (
    <nav className="nav" aria-label="Rooms">
      <div className="brand"><Owl />Strix</div>
      <div style={{ display: "flex", flexDirection: "column", gap: 2 }}>
        <button className="btn" aria-current={view.kind === "lobby" ? "page" : undefined} onClick={() => onView({ kind: "lobby" })}>
          {Icon.plus()}New room
        </button>
        <button className="btn" aria-current={view.kind === "connections" ? "page" : undefined} onClick={() => onView({ kind: "connections" })}>
          {Icon.plug()}Connections
        </button>
        <button className="btn" aria-current={view.kind === "roles" ? "page" : undefined} onClick={() => onView({ kind: "roles" })}>
          {Icon.addAgent()}Roles
        </button>
      </div>
      <div>
        <h2>Rooms</h2>
        {props.error && <p className="small err" style={{ padding: "0 12px" }}>Hub not reachable: {props.error}</p>}
        {rooms.length === 0 && !props.error && <p className="small muted" style={{ padding: "0 12px" }}>No rooms yet.</p>}
        {rooms.map((r) => (
          <button key={r.code} className="nav-item"
            aria-current={view.kind === "room" && view.code === r.code ? "page" : undefined}
            onClick={() => onView({ kind: "room", code: r.code })}>
            <span>
              {r.name}
              {r.pending_permissions > 0 && (
                <span className="badge" title={`${r.pending_permissions} waiting for permission`}
                  aria-label={`${r.pending_permissions} waiting for permission`}>{r.pending_permissions}</span>
              )}
            </span>
            <span className="sub">{r.project ?? "No folder"}</span>
          </button>
        ))}
      </div>
    </nav>
  );
}
