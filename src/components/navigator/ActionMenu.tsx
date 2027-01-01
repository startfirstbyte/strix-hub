import { useImperativeHandle, useLayoutEffect, useRef, useState, type ReactNode, type Ref } from "react";

/** The confirmation dialog behind one menu item. */
export interface DialogSpec {
  title: string;
  /** Verb phrase in the failure line "Could not {action}: …". */
  action: string;
  confirm: string;
  body: ReactNode;
  /** Blocks the confirm button and Enter, for example while the input is invalid. */
  disabled?: boolean;
  /** Runs when the dialog is about to open, to prefill the caller's fields. */
  onOpen?: () => void;
  /** A rejection keeps the dialog open and shows its reason. */
  onConfirm: () => Promise<void>;
}

/** One menu item: it opens `dialog` or runs `onSelect`. `danger` marks both the item and its confirm button. */
export type MenuAction = { label: string; danger?: boolean } & (
  { dialog: DialogSpec; onSelect?: never } | { onSelect: () => void; dialog?: never });

/** Lets the owner open an item's dialog without going through the menu. */
export interface ActionMenuHandle {
  openDialog: (index: number) => void;
}

type Panel = { kind: "menu"; focus: "first" | "last" } | { kind: "dialog"; index: number };

/** The item a navigation key moves to; the arrows wrap around the ends. */
function nextFocusIndex(key: string, current: number, last: number) {
  if (key === "Home") return 0;
  if (key === "End") return last;
  if (key === "ArrowDown") return current >= last ? 0 : current + 1;
  return current <= 0 ? last : current - 1;
}

function moveFocus(key: string, items: NodeListOf<HTMLButtonElement>, from: EventTarget) {
  const current = Array.from(items).indexOf(from as HTMLButtonElement);
  const last = items.length - 1;
  items[nextFocusIndex(key, current, last)].focus();
}

interface ActionMenuProps {
  /** Class of the ⋯ trigger button. */
  className: string;
  ariaLabel: string;
  title: string;
  /** Accessible name of the menu itself. */
  menuLabel: string;
  actions: readonly MenuAction[];
  ref?: Ref<ActionMenuHandle>;
}

export default function ActionMenu({ className, ariaLabel, title, menuLabel, actions, ref }: ActionMenuProps) {
  const trigger = useRef<HTMLButtonElement>(null);
  const menu = useRef<HTMLDivElement>(null);
  const dialog = useRef<HTMLDialogElement>(null);
  const [panel, setPanel] = useState<Panel | null>(null);
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);
  const expanded = panel?.kind === "menu";
  const active = panel?.kind === "dialog" ? actions[panel.index].dialog : null;

  function close() {
    dialog.current?.close();
    setPanel(null);
    setError("");
    trigger.current?.focus();
  }

  function openDialog(index: number) {
    const spec = actions[index].dialog;
    if (!spec) return;
    spec.onOpen?.();
    setPanel({ kind: "dialog", index });
  }

  function select(item: MenuAction, index: number) {
    if (!item.onSelect) return openDialog(index);
    close();
    item.onSelect();
  }

  useImperativeHandle(ref, () => ({ openDialog }));

  useLayoutEffect(() => {
    const box = menu.current;
    if (box && trigger.current) {
      const anchor = trigger.current.getBoundingClientRect();
      box.style.left = Math.max(4, anchor.right - box.offsetWidth) + "px";
      box.style.top = (anchor.bottom + box.offsetHeight > window.innerHeight
        ? Math.max(4, anchor.top - box.offsetHeight) : anchor.bottom) + "px";
      const items = box.querySelectorAll("button");
      items[panel?.kind === "menu" && panel.focus === "last" ? items.length - 1 : 0].focus();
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
    if (busy || !active || active.disabled) return;
    setBusy(true);
    try {
      await active.onConfirm();
      close();
    } catch (reason) {
      setError(String(reason));
    } finally {
      setBusy(false);
    }
  }

  const danger = panel?.kind === "dialog" && actions[panel.index].danger;

  return <>
    <button ref={trigger} className={className} aria-label={ariaLabel} title={title}
      aria-haspopup="menu" aria-expanded={expanded}
      onClick={() => setPanel(expanded ? null : { kind: "menu", focus: "first" })}
      onKeyDown={event => {
        if (event.key === "ArrowDown" || event.key === "ArrowUp") {
          event.preventDefault();
          setPanel({ kind: "menu", focus: event.key === "ArrowDown" ? "first" : "last" });
        }
      }}>⋯</button>
    {expanded && <div className="menu room-actions" ref={menu} role="menu" aria-label={menuLabel}
      onKeyDown={event => {
        if (event.key === "Tab") return close();
        if (event.key === "Escape") {
          event.preventDefault();
          return close();
        }
        if (["ArrowUp", "ArrowDown", "Home", "End"].includes(event.key)) {
          event.preventDefault();
          moveFocus(event.key, event.currentTarget.querySelectorAll("button"), event.target);
        }
      }}>
      {actions.map((item, index) => <button key={item.label} role="menuitem" tabIndex={-1}
        className={item.danger ? "btn room-delete" : "btn"} onClick={() => select(item, index)}>{item.label}</button>)}
    </div>}
    {active && <dialog ref={dialog} className="dialog room-action-dialog" aria-label={active.title}
      onCancel={event => {
        event.preventDefault();
        if (!busy) close();
      }}
      onKeyDown={event => {
        if (event.key === "Enter" && (event.target as HTMLElement).tagName === "INPUT"
          && !event.nativeEvent.isComposing) void submit();
      }}>
      <h2>{active.title}</h2>
      {active.body}
      {error && <p className="small err" role="alert">Could not {active.action}: {error}</p>}
      <div className="row">
        <button className="btn" disabled={busy} onClick={close}>Cancel</button>
        <button className={danger ? "btn room-delete" : "btn"} disabled={busy || active.disabled}
          onClick={submit}>{active.confirm}</button>
      </div>
    </dialog>}
  </>;
}
