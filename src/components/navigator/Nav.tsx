import { useState } from "react";
import type { View } from "../../App";
import type { RoomInfo } from "../../lib/api";
import { Icon } from "../../lib/icons";

import Splitter from "../workspace/Splitter";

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
  onPin: (code: string, pinned: boolean) => Promise<void>;
}) {
  const { rooms, view, onView } = props;
  const [collapsed, setCollapsed] = useState<ReadonlySet<string>>(new Set());
  const [compact, setCompact] = useState(false);
  const [width, setWidth] = useState(() => {
    try {
      const saved = Number(localStorage.getItem("strix.sidebarWidth"));
      if (Number.isFinite(saved) && saved >= 180 && saved <= 420) return saved;
    } catch { /* Storage may be unavailable. */ }
    return 272;
  });
  const [pinError, setPinError] = useState<string | null>(null);
  const groups = new Map<string, { title: string; rooms: RoomInfo[] }>();
  groups.set("pinned", { title: "Pinned", rooms: [] });
  for (const room of rooms) {
    const key = room.pinned ? "pinned" : room.project_id == null ? "unfiled" : String(room.project_id);
    let group = groups.get(key);
    if (!group) {
      group = { title: room.project ?? room.folder ?? "No folder", rooms: [] };
      groups.set(key, group);
    }
    group.rooms.push(room);
  }
  function toggleGroup(key: string) {
    setCollapsed(previous => {
      const next = new Set(previous);
      if (next.has(key)) next.delete(key);
      else next.add(key);
      return next;
    });
  }
  function renderRoom(room: RoomInfo) {
    const pinLabel = `${room.pinned ? "Unpin" : "Pin"} ${room.name}`;
    return <div className="nav-row" key={room.code}>
      <button className="nav-item" title={room.name} aria-label={room.pending_permissions
        ? `${room.name}, ${room.pending_permissions} waiting for permission` : room.name}
        aria-current={view.kind === "room" && view.code === room.code ? "page" : undefined}
        onClick={() => onView({ kind: "room", code: room.code })}>
        <span className="nav-title"><span>{compact ? Array.from(room.name)[0] : room.name}</span>
          {room.pending_permissions > 0 && <span className="badge">{room.pending_permissions}</span>}</span>
      </button>
      <button className="nav-pin" aria-label={pinLabel} title={pinLabel} aria-pressed={room.pinned}
        onClick={() => {
          setPinError(null);
          props.onPin(room.code, !room.pinned).catch(error => setPinError(String(error)));
        }}>{Icon.pin(16)}</button>
    </div>;
  }
  return <>
    <nav className={compact ? "nav compact" : "nav"} aria-label="Rooms"
      style={{ flexBasis: compact ? 64 : `min(${width}px, max(180px, calc(100% - 327px)))` }}>
      <div className="brand"><Owl /><span>Strix</span>
        <button className="btn" aria-expanded={!compact} aria-label={compact ? "Expand sidebar" : "Collapse sidebar"}
          title={compact ? "Expand sidebar" : "Collapse sidebar"} onClick={() => setCompact(!compact)}>{compact ? "›" : "‹"}</button>
      </div>
      <div className="nav-actions">
        <button className="btn" aria-label="New room" title="New room" aria-current={view.kind === "lobby" ? "page" : undefined}
          onClick={() => onView({ kind: "lobby" })}>{Icon.plus()}<span>New room</span></button>
        <button className="btn" aria-label="Connections" title="Connections" aria-current={view.kind === "connections" ? "page" : undefined}
          onClick={() => onView({ kind: "connections" })}>{Icon.plug()}<span>Connections</span></button>
      </div>
      {props.error && <p className="small err">Hub not reachable: {props.error}</p>}
      {pinError && <p className="small err" role="alert">Could not pin: {pinError}</p>}
      {!rooms.length && !props.error && <p className="small muted">No rooms yet.</p>}
      <div className="nav-groups">{Array.from(groups, ([key, group]) => group.rooms.length > 0 && (
        <div key={key} className="nav-group">
          {!compact && <button className="nav-project" aria-expanded={!collapsed.has(key)}
            onClick={() => toggleGroup(key)}>{group.title}{Icon.chevronDown(14)}</button>}
          {(compact || !collapsed.has(key)) && group.rooms.map(renderRoom)}
        </div>
      ))}</div>
    </nav>
    {!compact && <Splitter sidebar onResize={setWidth} />}
  </>;
}
