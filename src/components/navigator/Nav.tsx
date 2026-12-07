import { useEffect, useRef, useState } from "react";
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

/** Một dòng phòng: nút mở phòng và nút ghim đứng cạnh nhau (không lồng nút). */
function RoomRow(props: {
  room: RoomInfo;
  current: boolean;
  sub?: string;
  pinRef?: (el: HTMLButtonElement | null) => void;
  onOpen: () => void;
  onPin: () => void;
}) {
  const r = props.room;
  const label = `${r.pinned ? "Unpin" : "Pin"} ${r.name}`;
  return (
    <div className="nav-row">
      <button className="nav-item" aria-current={props.current ? "page" : undefined} onClick={props.onOpen}>
        <span>
          {r.name}
          {r.pending_permissions > 0 && (
            <span className="badge" title={`${r.pending_permissions} waiting for permission`}
              aria-label={`${r.pending_permissions} waiting for permission`}>{r.pending_permissions}</span>
          )}
        </span>
        {props.sub && <span className="sub">{props.sub}</span>}
      </button>
      <button ref={props.pinRef} className="nav-pin" aria-pressed={r.pinned} aria-label={label} title={label}
        onClick={props.onPin}>
        {Icon.pin(16)}
      </button>
    </div>
  );
}

/** Dự án suy ra từ các phòng đang mở (phòng đã đóng không hiện ở menu). */
function byProject(rooms: RoomInfo[]) {
  const projects = new Map<number, { id: number; name: string; folder: string; rooms: RoomInfo[] }>();
  for (const r of rooms) {
    if (r.project_id == null) continue;
    const p = projects.get(r.project_id) ?? { id: r.project_id, name: r.project ?? "", folder: r.folder ?? "", rooms: [] };
    p.rooms.push(r);
    projects.set(p.id, p);
  }
  // Theo tên để danh sách không nhảy chỗ mỗi lần phòng có tin.
  return [...projects.values()].sort((a, b) => a.name.localeCompare(b.name) || a.folder.localeCompare(b.folder));
}

export default function Nav(props: {
  rooms: RoomInfo[];
  error: string | null;
  view: View;
  onView: (v: View) => void;
  onPin: (code: string, pinned: boolean) => Promise<void>;
}) {
  const { rooms, view, onView } = props;
  const [expanded, setExpanded] = useState<number[]>([]);
  const [pinError, setPinError] = useState<string | null>(null);
  // Ghim làm dòng đổi mục (Pinned <-> Recent): trả focus bàn phím về nút ghim của nó.
  const refocus = useRef<{ code: string; pinned: boolean } | null>(null);
  const pinButtons = useRef(new Map<string, HTMLButtonElement>());
  useEffect(() => {
    const want = refocus.current;
    if (!want || rooms.find((r) => r.code === want.code)?.pinned !== want.pinned) return;
    refocus.current = null;
    if (document.activeElement === document.body) pinButtons.current.get(want.code)?.focus();
  }, [rooms]);

  const pin = (r: RoomInfo, moves: boolean) => {
    setPinError(null);
    if (moves) refocus.current = { code: r.code, pinned: !r.pinned };
    props.onPin(r.code, !r.pinned).catch((e) => setPinError(String(e)));
  };
  const row = (r: RoomInfo, sub: string | undefined, main: boolean) => (
    <RoomRow key={r.code} room={r} sub={sub}
      current={view.kind === "room" && view.code === r.code}
      pinRef={main ? (el) => { if (el) pinButtons.current.set(r.code, el); else pinButtons.current.delete(r.code); } : undefined}
      onOpen={() => onView({ kind: "room", code: r.code })}
      onPin={() => pin(r, main)} />
  );
  const pinned = rooms.filter((r) => r.pinned);
  const recent = rooms.filter((r) => !r.pinned);
  const projects = byProject(rooms);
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
      {props.error && <p className="small err" style={{ padding: "0 12px" }}>Hub not reachable: {props.error}</p>}
      {pinError && <p className="small err" role="alert" style={{ padding: "0 12px" }}>Could not pin: {pinError}</p>}
      {rooms.length === 0 && !props.error && <p className="small muted" style={{ padding: "0 12px" }}>No rooms yet.</p>}
      {pinned.length > 0 && (
        <div>
          <h2>Pinned</h2>
          {pinned.map((r) => row(r, r.project ?? "No folder", true))}
        </div>
      )}
      {recent.length > 0 && (
        <div>
          <h2>Recent</h2>
          {recent.map((r) => row(r, r.project ?? "No folder", true))}
        </div>
      )}
      {projects.length > 0 && (
        <div>
          <h2>Projects</h2>
          {projects.map((p) => {
            const open = expanded.includes(p.id);
            return (
              <div key={p.id}>
                <button className="nav-project" aria-expanded={open} title={p.folder}
                  onClick={() => setExpanded(open ? expanded.filter((id) => id !== p.id) : [...expanded, p.id])}>
                  {Icon.chevronDown(16)}{Icon.folder(16)}<span>{p.name}</span>
                </button>
                {open && <div className="nav-sub">{p.rooms.map((r) => row(r, undefined, false))}</div>}
              </div>
            );
          })}
        </div>
      )}
    </nav>
  );
}
