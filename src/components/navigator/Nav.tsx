import { useState } from "react";
import type { View } from "../../App";
import type { RoomInfo } from "../../lib/api";
import { Icon } from "../../lib/icons";

import Splitter from "../shared/Splitter";
import ProjectActions, { type ProjectHandlers } from "./ProjectActions";
import RoomActions, { type RoomHandlers } from "./RoomActions";

export default function Nav(props: RoomHandlers & ProjectHandlers & {
  open: boolean;
  rooms: RoomInfo[];
  error: string | null;
  view: View;
  onView: (v: View) => void;
  onPin: (code: string, pinned: boolean) => Promise<void>;
}) {
  const { rooms, view, onView } = props;
  const [collapsed, setCollapsed] = useState<ReadonlySet<string>>(() => {
    try {
      const saved: unknown = JSON.parse(localStorage.getItem("strix.sidebarCollapsed") ?? "[]");
      if (Array.isArray(saved)) return new Set(saved.filter((key): key is string => typeof key === "string"));
    } catch { /* Storage may be unavailable or hold invalid JSON. */ }
    return new Set();
  });
  const [width, setWidth] = useState(() => {
    try {
      const saved = Number(localStorage.getItem("strix.sidebarWidth"));
      if (Number.isFinite(saved) && saved >= 180 && saved <= 420) return saved;
    } catch { /* Storage may be unavailable. */ }
    return 272;
  });
  const [pinError, setPinError] = useState<string | null>(null);
  const groups = new Map<string, { title: string; folder: string | null; projectId: number | null; rooms: RoomInfo[] }>();
  for (const room of rooms) {
    const key = room.project_id == null ? "unfiled" : String(room.project_id);
    let group = groups.get(key);
    if (!group) {
      group = { title: room.project ?? room.folder ?? "No folder", folder: room.folder,
        projectId: room.project_id ?? null, rooms: [] };
      groups.set(key, group);
    }
    group.rooms.push(room);
  }
  // The Hub lists rooms by activity. The sidebar keeps its own fixed order, so opening or messaging a room moves nothing.
  const sortedGroups = Array.from(groups).sort(([, a], [, b]) =>
    Number(a.projectId == null) - Number(b.projectId == null)
      || a.title.localeCompare(b.title, undefined, { numeric: true, sensitivity: "base" })
      || (a.projectId ?? 0) - (b.projectId ?? 0));
  // A pinned room stays in its project group and moves to the top of it. The rest are newest first.
  for (const group of groups.values()) group.rooms.sort((a, b) => Number(b.pinned) - Number(a.pinned) || b.id - a.id);
  function toggleGroup(key: string) {
    const next = new Set(collapsed);
    if (next.has(key)) next.delete(key);
    else next.add(key);
    setCollapsed(next);
    try {
      localStorage.setItem("strix.sidebarCollapsed", JSON.stringify([...next]));
    } catch { /* Storage may be unavailable. */ }
  }
  function renderRoom(room: RoomInfo) {
    const pinLabel = `${room.pinned ? "Unpin" : "Pin"} ${room.name}`;
    return <div className="nav-row" key={room.code}>
      <button className="nav-item" title={room.name} aria-label={room.pending_permissions
        ? `${room.name}, ${room.pending_permissions} waiting for permission` : room.name}
        aria-current={view.kind === "room" && view.code === room.code ? "page" : undefined}
        onClick={() => onView({ kind: "room", code: room.code })}>
        <span className="nav-title">
          {room.pinned && <span className="nav-pin-mark" aria-hidden="true">{Icon.pin(12)}</span>}
          <span className="nav-name">{room.name}</span>
          {room.pending_permissions > 0 && <span className="badge">{room.pending_permissions}</span>}</span>
      </button>
      <div className="nav-row-actions">
        <button className="nav-pin" aria-label={pinLabel} title={pinLabel} aria-pressed={room.pinned}
          onClick={() => {
            setPinError(null);
            props.onPin(room.code, !room.pinned).catch(error => setPinError(String(error)));
          }}>{Icon.pin(16)}</button>
        <RoomActions room={room} onRename={props.onRename} onDelete={props.onDelete} />
      </div>
    </div>;
  }
  return <>
    <nav className="nav" aria-label="Rooms" inert={!props.open}
      style={{ flexBasis: width, marginLeft: props.open ? 0 : `calc(-${width}px - var(--divider-width))` }}>
      <div className="nav-actions">
        <button className="btn nav-new" aria-label="New room" title="New room" aria-current={view.kind === "lobby" ? "page" : undefined}
          onClick={() => onView({ kind: "lobby" })}>{Icon.plus()}<span>New room</span></button>
        <button className="btn" aria-label="Connections" title="Connections" aria-current={view.kind === "connections" ? "page" : undefined}
          onClick={() => onView({ kind: "connections" })}>{Icon.plug()}<span>Connections</span></button>
        <button className="btn" aria-label="Skills" title="Skills" aria-current={view.kind === "skills" ? "page" : undefined}
          onClick={() => onView({ kind: "skills" })}>{Icon.book()}<span>Skills</span></button>
      </div>
      {props.error && <p className="small err">Hub not reachable: {props.error}</p>}
      {pinError && <p className="small err" role="alert">Could not pin: {pinError}</p>}
      {!rooms.length && !props.error && <p className="small muted">No rooms yet.</p>}
      <div className="nav-groups">{sortedGroups.map(([key, group]) => {
        const isCollapsed = collapsed.has(key);
        // Only a collapsed header sums requests; an expanded group shows them on each room.
        const hiddenPending = isCollapsed ? group.rooms.reduce((sum, room) => sum + room.pending_permissions, 0) : 0;
        return group.rooms.length > 0 && (
          <div key={key} className="nav-group">
            <div className="nav-project-row">
              <button className="nav-project" aria-expanded={!isCollapsed} title={group.title}
                aria-label={hiddenPending ? `${group.title}, ${hiddenPending} waiting for permission` : undefined}
                onClick={() => toggleGroup(key)}>
                <span className="nav-project-name">{group.title}</span>{Icon.chevronDown(14)}
                {isCollapsed && <span className="nav-count">{group.rooms.length}</span>}
                {hiddenPending > 0 && <span className="badge">{hiddenPending}</span>}</button>
              {group.folder && group.projectId != null && <ProjectActions
                project={{ id: group.projectId, name: group.title, folder: group.folder,
                  openRooms: group.rooms.length,
                  folderMissing: group.rooms.some(room => room.folder_missing),
                  hasWorktrees: group.rooms.some(room => room.work_folder) }}
                onNewRoom={() => onView({ kind: "lobby", folder: group.folder ?? undefined })}
                onUpdateProject={props.onUpdateProject} onDeleteProject={props.onDeleteProject} />}
            </div>
            {!isCollapsed && group.rooms.map(renderRoom)}
          </div>
        );
      })}</div>
    </nav>
    <Splitter sidebar onResize={setWidth} />
  </>;
}
