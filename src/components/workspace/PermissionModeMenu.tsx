import { useEffect, useRef, useState } from "react";
import type { PermissionModeMessages, RoomPermissionMode } from "../../lib/api";

const MODES = [
  { value: "auto", label: "Auto", description: "Runs eligible work automatically within provider rules." },
  { value: "manual", label: "Manual", description: "Asks before edits and most commands." },
  { value: "accept_edits", label: "Accept edits", description: "Allows ordinary project edits. Commands can still ask." },
  { value: "plan", label: "Plan", description: "Explores and proposes a plan. Change modes and send a follow-up to implement it." },
] as const;

export interface PermissionModeMenuProps {
  value: RoomPermissionMode | null;
  limits?: PermissionModeMessages;
  notices?: PermissionModeMessages;
  saving: boolean;
  working: boolean;
  error: string | null;
  onSelect: (mode: RoomPermissionMode) => void;
}

export default function PermissionModeMenu({ value, limits, notices, saving, onSelect }: PermissionModeMenuProps) {
  const [open, setOpen] = useState(false);
  const container = useRef<HTMLDivElement>(null);
  const trigger = useRef<HTMLButtonElement>(null);
  const options = useRef<HTMLDivElement>(null);
  const label = MODES.find((mode) => mode.value === value)?.label ?? "Current settings";

  useEffect(() => {
    if (!open) return;
    const current = options.current?.querySelector<HTMLButtonElement>('[aria-checked="true"]');
    (current ?? options.current?.querySelector("button"))?.focus();

    // A button press can blur the previous option before the click reaches its target.
    function dismissOutside(event: Event) {
      if (!container.current?.contains(event.target as Node)) setOpen(false);
    }
    document.addEventListener("pointerdown", dismissOutside, true);
    document.addEventListener("focusin", dismissOutside, true);
    return () => {
      document.removeEventListener("pointerdown", dismissOutside, true);
      document.removeEventListener("focusin", dismissOutside, true);
    };
  }, [open]);

  function close() {
    setOpen(false);
    trigger.current?.focus();
  }

  return (
    <div className="permission-mode" ref={container}>
      <button ref={trigger} type="button" className="btn small permission-mode-trigger"
        aria-label={`Permission mode: ${label}`} aria-haspopup="menu" aria-expanded={open} aria-disabled={saving}
        onClick={() => { if (!saving) setOpen(!open); }}
        onKeyDown={(event) => {
          if (event.key === "ArrowDown" && !saving) {
            event.preventDefault();
            setOpen(true);
          }
        }}>
        {saving ? "Saving…" : label}<span aria-hidden="true">⌄</span>
      </button>
      {open && (
        <div ref={options} className="permission-mode-menu" role="menu" aria-label="Permission mode"
          onKeyDown={(event) => {
            if (event.key === "Escape") {
              event.preventDefault();
              close();
              return;
            }
            const keys = ["ArrowDown", "ArrowUp", "Home", "End"];
            if (!keys.includes(event.key)) return;
            event.preventDefault();
            const items = Array.from(event.currentTarget.querySelectorAll("button"));
            const current = items.findIndex((item) => item === event.target);
            let next = 0;
            if (event.key === "End") next = items.length - 1;
            if (event.key === "ArrowDown") next = (current + 1) % items.length;
            if (event.key === "ArrowUp") next = (current - 1 + items.length) % items.length;
            items[next]?.focus();
          }}>
          <div className="permission-mode-title">Permission mode</div>
          {MODES.map(({ value: mode, label: modeLabel, description }) => {
            const unavailable = limits?.[mode]?.join(" ");
            return (
              <button key={mode} type="button" className="permission-mode-option" role="menuitemradio"
                aria-checked={value === mode} aria-disabled={!!unavailable} tabIndex={-1}
                onClick={() => {
                  if (unavailable) return;
                  close();
                  if (value !== mode) onSelect(mode);
                }}>
                <span className="permission-mode-name">
                  {modeLabel}{value === mode && <span aria-hidden="true">✓</span>}
                </span>
                <span>{unavailable || description}</span>
                {notices?.[mode]?.map((notice) => <span key={notice}>{notice}</span>)}
              </button>
            );
          })}
        </div>
      )}
    </div>
  );
}
