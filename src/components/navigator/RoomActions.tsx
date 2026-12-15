import { useLayoutEffect, useRef, useState } from "react";
import type { RoomInfo } from "../../lib/api";

export interface RoomHandlers {
  onRename: (code: string, name: string) => Promise<void>;
  onDelete: (code: string) => Promise<void>;
}

export default function RoomActions({ room, onRename, onDelete }: RoomHandlers & { room: RoomInfo }) {
  const trigger = useRef<HTMLButtonElement>(null);
  const menu = useRef<HTMLDivElement>(null);
  const dialog = useRef<HTMLDialogElement>(null);
  const [panel, setPanel] = useState<"first" | "last" | "rename" | "delete" | null>(null);
  const [name, setName] = useState("");
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);
  const expanded = panel === "first" || panel === "last";
  const rename = panel === "rename";
  const trimmed = name.trim();
  const invalid = !trimmed || Array.from(trimmed).length > 100;

  function close() {
    dialog.current?.close();
    setPanel(null);
    setError("");
    trigger.current?.focus();
  }

  useLayoutEffect(() => {
    const box = menu.current;
    if (box && trigger.current) {
      const anchor = trigger.current.getBoundingClientRect();
      box.style.left = Math.max(4, anchor.right - box.offsetWidth) + "px";
      box.style.top = (anchor.bottom + box.offsetHeight > window.innerHeight
        ? Math.max(4, anchor.top - box.offsetHeight) : anchor.bottom) + "px";
      box.querySelectorAll("button")[panel === "last" ? 1 : 0].focus();
    }
    dialog.current?.showModal();
    dialog.current?.querySelector("input")?.select();
  }, [panel]);

  // A layout effect, so these listeners are gone before showModal moves focus into the dialog.
  useLayoutEffect(() => {
    if (!expanded) return;
    function dismiss(event: Event) {
      const target = event.target as Node;
      if (!menu.current?.contains(target) && !trigger.current?.contains(target)) setPanel(null);
    }
    document.addEventListener("pointerdown", dismiss);
    document.addEventListener("focusin", dismiss);
    document.addEventListener("scroll", dismiss, true);
    return () => {
      document.removeEventListener("pointerdown", dismiss);
      document.removeEventListener("focusin", dismiss);
      document.removeEventListener("scroll", dismiss, true);
    };
  }, [expanded]);

  async function submit() {
    if (busy || (rename && invalid)) return;
    setBusy(true);
    try {
      if (rename) await onRename(room.code, trimmed);
      else await onDelete(room.code);
      close();
    } catch (reason) {
      setError(String(reason));
    } finally {
      setBusy(false);
    }
  }

  return <>
    <button ref={trigger} className="nav-pin" aria-label={`More actions for ${room.name}`}
      title="Room actions" aria-haspopup="menu" aria-expanded={expanded}
      onClick={() => setPanel(expanded ? null : "first")}
      onKeyDown={event => {
        if (event.key === "ArrowDown" || event.key === "ArrowUp") {
          event.preventDefault();
          setPanel(event.key === "ArrowDown" ? "first" : "last");
        }
      }}>⋯</button>
    {expanded && <div className="menu room-actions" ref={menu} role="menu" aria-label="Room actions"
      onKeyDown={event => {
        if (event.key === "Tab") return close();
        if (event.key === "Escape") {
          event.preventDefault();
          return close();
        }
        const items = event.currentTarget.querySelectorAll("button");
        if (["ArrowUp", "ArrowDown", "Home", "End"].includes(event.key)) {
          event.preventDefault();
          const first = event.key === "Home" || (event.key !== "End" && event.target === items[1]);
          items[first ? 0 : 1].focus();
        }
      }}>
      <button role="menuitem" tabIndex={-1} className="btn" onClick={() => {
        setName(room.name);
        setPanel("rename");
      }}>Rename</button>
      <button role="menuitem" tabIndex={-1} className="btn room-delete" onClick={() => setPanel("delete")}>Delete</button>
    </div>}
    {(rename || panel === "delete") && <dialog ref={dialog} className="dialog room-action-dialog"
      aria-label={rename ? "Rename room" : "Delete room"} onCancel={event => {
        event.preventDefault();
        if (!busy) close();
      }}>
      <h2>{rename ? "Rename room" : "Delete room?"}</h2>
      {rename ? <label>Room name (1–100 characters)
        <input className="field" value={name} onChange={event => setName(event.target.value)}
          onKeyDown={event => {
            if (event.key === "Enter" && !event.nativeEvent.isComposing) void submit();
          }} />
      </label> : <p>Deleting “{room.name}” will stop its running agents and permanently remove its history
        and exclusive uploads. This cannot be undone. Other project files and canvas designs will stay in place.</p>}
      {error && <p className="small err" role="alert">Could not {panel}: {error}</p>}
      <div className="row">
        <button className="btn" disabled={busy} onClick={close}>Cancel</button>
        <button className={rename ? "btn" : "btn room-delete"} disabled={busy || (rename && invalid)}
          onClick={submit}>{rename ? "Save" : "Delete room"}</button>
      </div>
    </dialog>}
  </>;
}
