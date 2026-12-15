import { getCurrentWindow } from "@tauri-apps/api/window";
import { useEffect, useState } from "react";
import type { View } from "../../App";
import type { RoomInfo } from "../../lib/api";
import { Icon } from "../../lib/icons";

import Splitter from "../shared/Splitter";
import RoomActions, { type RoomHandlers } from "./RoomActions";

function WindowControls({ preview }: { preview: boolean }) {
  const [appWindow] = useState(() => preview ? null : getCurrentWindow());
  const nativeFullscreen = !!appWindow && /Macintosh/.test(navigator.userAgent);
  const [expanded, setExpanded] = useState(false);
  async function toggleWindow() {
    if (!appWindow) return;
    if (nativeFullscreen) {
      await appWindow.setFullscreen(!(await appWindow.isFullscreen()));
    } else {
      await appWindow.toggleMaximize();
    }
  }

  useEffect(() => {
    if (!appWindow) return;
    let active = true;
    const refresh = async () => {
      const next = nativeFullscreen ? await appWindow.isFullscreen() : await appWindow.isMaximized();
      if (active) setExpanded(next);
    };
    const unlisten = appWindow.onResized(refresh);
    void refresh();
    return () => {
      active = false;
      void unlisten.then(stop => stop());
    };
  }, [appWindow, nativeFullscreen]);

  const restoreIcon = "M3 3V1h8v8H9 M1 3h8v8H1Z";
  const maximizeIcon = "M1 1h10v10H1Z";
  const toggle = nativeFullscreen
    ? (expanded ? "Exit Full Screen" : "Enter Full Screen")
    : (expanded ? "Restore" : "Maximize");
  return <div className="window-controls">
    <button className="win-btn" aria-label="Minimize" title="Minimize" onClick={() => appWindow?.minimize()}>
      <svg aria-hidden="true" viewBox="0 0 12 12"><path d="M1 6h10" /></svg>
    </button>
    <button className="win-btn" aria-label={toggle} title={toggle} onClick={toggleWindow}>
      <svg aria-hidden="true" viewBox="0 0 12 12">
        <path d={expanded ? restoreIcon : maximizeIcon} data-restore={preview ? restoreIcon : undefined} />
      </svg>
    </button>
    <button className="win-btn is-close" aria-label="Close" title="Close" onClick={() => appWindow?.close()}>
      <svg aria-hidden="true" viewBox="0 0 12 12"><path d="M1 1l10 10M11 1L1 11" /></svg>
    </button>
  </div>;
}

export function AppHeader({ open, onToggle, roomHeader, previewWindow = false }: {
  open: boolean;
  onToggle: () => void;
  previewWindow?: boolean;
  roomHeader?: (element: HTMLDivElement | null) => void;
}) {
  const label = open ? "Collapse sidebar" : "Expand sidebar";
  return <header className="app-header" data-tauri-drag-region="">
    <button className="btn icon-btn-sm nav-toggle" aria-expanded={open} aria-label={label}
      title={label} onClick={onToggle}>{Icon.sidebar(16)}</button>
    <div className="header-content" ref={roomHeader} data-tauri-drag-region="" />
    {(previewWindow || (typeof window !== "undefined" && "__TAURI_INTERNALS__" in window)) &&
      <WindowControls preview={previewWindow} />}
  </header>;
}

export default function Nav(props: RoomHandlers & {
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
  const groups = new Map<string, { title: string; folder: string | null; rooms: RoomInfo[] }>();
  groups.set("pinned", { title: "Pinned", folder: null, rooms: [] });
  for (const room of rooms) {
    const key = room.pinned ? "pinned" : room.project_id == null ? "unfiled" : String(room.project_id);
    let group = groups.get(key);
    if (!group) {
      group = { title: room.project ?? room.folder ?? "No folder", folder: room.folder, rooms: [] };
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
      <RoomActions room={room} onRename={props.onRename} onDelete={props.onDelete} />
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
          <div className="nav-project-row">
            <button className="nav-project" aria-expanded={!collapsed.has(key)}
              onClick={() => toggleGroup(key)}>{group.title}{Icon.chevronDown(14)}</button>
            {group.folder && <button className="nav-pin nav-project-add" aria-label={`New room in ${group.title}`}
              title={`New room in ${group.title}`}
              onClick={() => onView({ kind: "lobby", folder: group.folder ?? undefined })}>{Icon.plus(16)}</button>}
          </div>
          {!collapsed.has(key) && group.rooms.map(renderRoom)}
        </div>
      ))}</div>
    </nav>
    <Splitter sidebar onResize={setWidth} />
  </>;
}
