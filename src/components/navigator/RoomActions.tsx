import { useState } from "react";
import type { RoomInfo } from "../../lib/api";
import ActionMenu from "./ActionMenu";

export interface RoomHandlers {
  onRename: (code: string, name: string) => Promise<void>;
  onDelete: (code: string) => Promise<void>;
}

export default function RoomActions({ room, onRename, onDelete }: RoomHandlers & { room: RoomInfo }) {
  const [name, setName] = useState("");
  const trimmed = name.trim();
  const invalid = !trimmed || Array.from(trimmed).length > 100;

  return <ActionMenu className="nav-pin" ariaLabel={`More actions for ${room.name}`} title="Room actions"
    menuLabel="Room actions" actions={[
      { label: "Rename", dialog: {
        title: "Rename room", action: "rename", confirm: "Save", disabled: invalid,
        onOpen: () => setName(room.name),
        onConfirm: () => onRename(room.code, trimmed),
        body: <label>Room name (1–100 characters)
          <input className="field" value={name} onChange={event => setName(event.target.value)} />
        </label>
      } },
      { label: "Delete", danger: true, dialog: {
        title: "Delete room?", action: "delete", confirm: "Delete room",
        onConfirm: () => onDelete(room.code),
        body: <>
          <p>Deleting “{room.name}” will stop its running agents and permanently remove its history
            and exclusive uploads. This cannot be undone. Other project files and canvas designs will stay in place.</p>
          {room.work_folder && <p>Its worktree <code>{room.work_folder}</code> and
            branch <code>strix/room-{room.code}</code> stay on disk, unless the room has no messages and nothing
            in the worktree changed.</p>}
        </>
      } }
    ]} />;
}
