import { useState } from "react";
import type { View } from "../../App";
import type { RoomInfo } from "../../lib/api";
import { Icon } from "../../lib/icons";

import Splitter from "../workspace/Splitter";

export function AppHeader({ open, onToggle, roomHeader }: {
  open: boolean;
  onToggle: () => void;
  roomHeader?: (element: HTMLDivElement | null) => void;
}) {
  const label = open ? "Collapse sidebar" : "Expand sidebar";
  return <header className="app-header">
    <button className="btn icon-btn-sm nav-toggle" aria-expanded={open} aria-label={label}
      title={label} onClick={onToggle}>{Icon.sidebar(16)}</button>
    <div className="header-content" ref={roomHeader} />
  </header>;
}

export default function Nav(props: {
  open: boolean;
  rooms: RoomInfo[];
  error: string | null;
  view: View;
  onView: (v: View) => void;
  onPin: (code: string, pinned: boolean) => Promise<void>;
}) {
  const { rooms, view, onView } = props;
  const [collapsed, setCollapsed] = useState<ReadonlySet<string>>(new Set());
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
        <span className="nav-title"><span>{room.name}</span>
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
    <nav className="nav" aria-label="Rooms" inert={!props.open}
      style={{ flexBasis: width, marginLeft: props.open ? 0 : `calc(-${width}px - var(--divider-width))` }}>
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
          <button className="nav-project" aria-expanded={!collapsed.has(key)}
            onClick={() => toggleGroup(key)}>{group.title}{Icon.chevronDown(14)}</button>
          {!collapsed.has(key) && group.rooms.map(renderRoom)}
        </div>
      ))}</div>
    </nav>
    <Splitter sidebar onResize={setWidth} />
  </>;
}
