import { useEffect, useRef, useState } from "react";
import type { Member, RoomPermissionMode } from "../../lib/api";
import { Icon } from "../../lib/icons";

const PERMISSION_MODES = [
  { value: "auto", label: "Auto", description: "Edits run; risky actions are reviewed." },
  { value: "full_access", label: "Full access", description: "All writers run with the fewest limits." },
] as const;

type MenuMode = (typeof PERMISSION_MODES)[number]["value"];

export function formatModeLabel(mode: RoomPermissionMode | null | undefined): string {
  switch (mode) {
    case "auto":
      return "Auto";
    case "full_access":
      return "Full access";
    default:
      return "Legacy settings";
  }
}

export interface PermissionModeMenuProps {
  value: RoomPermissionMode | null;
  fullAccessSession?: boolean;
  /** A Full access turn runs: Auto continues it, Revoke stops it. */
  fullAccessTurn?: boolean;
  fullAccessWriters?: Pick<Member, "label">[];
  saving: boolean;
  working: boolean;
  error: string | null;
  onSelect: (mode: "auto") => void;
  onGrantFullAccess?: () => void;
  onRevokeFullAccess?: () => void;
  /** Set only for a room that does not exist yet: the folder it will open in, or null before one is chosen. */
  newRoomFolder?: string | null;
  disabled?: boolean;
}

export default function PermissionModeMenu({
  value,
  fullAccessSession,
  fullAccessTurn,
  fullAccessWriters = [],
  saving,
  onSelect,
  onGrantFullAccess,
  onRevokeFullAccess,
  newRoomFolder,
  disabled,
}: PermissionModeMenuProps) {
  const [open, setOpen] = useState(false);
  const [confirmingFullAccess, setConfirmingFullAccess] = useState(false);
  const container = useRef<HTMLDivElement>(null);
  const trigger = useRef<HTMLButtonElement>(null);
  const options = useRef<HTMLDivElement>(null);

  const fullAccessActive = value === "full_access" || Boolean(fullAccessSession);
  const isLegacy = value === null;
  const label = formatModeLabel(value);
  const hasEligibleWriters = fullAccessWriters.length > 0;
  const writerNames = fullAccessWriters.map((writer) => writer.label).join(", ");
  const newRoom = newRoomFolder !== undefined;
  const locked = saving || Boolean(disabled);

  useEffect(() => {
    if (!open) {
      // eslint-disable-next-line react-hooks/set-state-in-effect -- closing the menu by any path drops the confirmation step.
      setConfirmingFullAccess(false);
      return;
    }
    if (confirmingFullAccess) {
      const target = options.current?.querySelector<HTMLElement>(".permission-mode-cancel");
      target?.focus();
    } else {
      const current = options.current?.querySelector<HTMLButtonElement>('[aria-checked="true"]');
      (current ?? options.current?.querySelector<HTMLButtonElement>('[role="menuitem"], [role="menuitemradio"]'))?.focus();
    }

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
  }, [open, confirmingFullAccess]);

  function close() {
    setConfirmingFullAccess(false);
    setOpen(false);
    trigger.current?.focus();
  }

  function unavailableReason(mode: MenuMode): string | undefined {
    if (mode === "full_access" && !fullAccessActive && !hasEligibleWriters) {
      return "No eligible writer is available for Full access.";
    }
    return undefined;
  }

  function describeMode(mode: MenuMode, description: string): string {
    if (mode === "auto" && fullAccessTurn) return "Stops the current step and continues in Auto.";
    return unavailableReason(mode) ?? description;
  }

  function selectMode(mode: MenuMode) {
    if (mode === "full_access") {
      if (fullAccessActive) {
        close();
        return;
      }
      setConfirmingFullAccess(true);
      return;
    }
    close();
    if (value !== mode) onSelect(mode);
  }

  function confirmGrant() {
    if (!hasEligibleWriters) return;
    close();
    onGrantFullAccess?.();
  }

  return (
    <div className="permission-mode" ref={container}>
      <button ref={trigger} type="button" className="permission-mode-trigger" data-mode={value ?? undefined}
        aria-label={`Permission mode: ${label}`} aria-haspopup="menu" aria-expanded={open} aria-disabled={locked}
        onClick={() => { if (!locked) setOpen(!open); }}
        onKeyDown={(event) => {
          if (event.key === "ArrowDown" && !locked) {
            event.preventDefault();
            setOpen(true);
          }
        }}>
        {Icon.shield(14)}{saving ? "Saving…" : label}{Icon.chevronDown(10)}
      </button>
      {open && !disabled && (
        <div ref={options} className="permission-mode-menu" role="menu" aria-label="Permission mode"
          onKeyDown={(event) => {
            if (event.key === "Escape") {
              event.preventDefault();
              if (confirmingFullAccess) setConfirmingFullAccess(false);
              else close();
              return;
            }
            if (confirmingFullAccess) return;
            const keys = ["ArrowDown", "ArrowUp", "Home", "End"];
            if (!keys.includes(event.key)) return;
            event.preventDefault();
            const items = Array.from(
              event.currentTarget.querySelectorAll<HTMLButtonElement>('[role="menuitem"], [role="menuitemradio"]'),
            );
            if (items.length === 0) return;
            const current = items.findIndex((item) => item === event.target);
            let next = 0;
            if (event.key === "End") next = items.length - 1;
            if (event.key === "ArrowDown") next = (current + 1) % items.length;
            if (event.key === "ArrowUp") next = (current - 1 + items.length) % items.length;
            items[next]?.focus();
          }}>
          {confirmingFullAccess ? (
            <div className="permission-mode-confirm" role="group" aria-label="Confirm Full access">
              <div className="permission-mode-title">Confirm Full access</div>
              {hasEligibleWriters ? (
                <div className="permission-mode-target">
                  Writers: <strong>{writerNames}</strong>
                </div>
              ) : (
                <div className="permission-mode-status" role="alert">
                  No eligible writer is available for Full access.
                </div>
              )}
              {typeof newRoomFolder === "string" && (
                <div className="permission-mode-target">
                  Folder: <strong>{newRoomFolder}</strong>
                </div>
              )}
              <p className="permission-mode-note">
                {newRoom
                  ? "Starts when the room opens. Lasts until you revoke it or Strix restarts."
                  : "Lasts until you revoke it or Strix restarts. Revoking stops running Full access turns."}
              </p>
              <div className="permission-mode-actions">
                <button type="button" className="btn small permission-mode-cancel" onClick={() => setConfirmingFullAccess(false)}>Cancel</button>
                <button type="button" className="btn small pri" disabled={!hasEligibleWriters} onClick={confirmGrant}>
                  Enable Full access
                </button>
              </div>
            </div>
          ) : (
            <>
              <div className="permission-mode-title">Permission mode</div>
              {isLegacy && (
                <div className="permission-mode-status" role="note">
                  {label} stays active until you choose Auto.
                </div>
              )}
              {fullAccessActive && (
                <div className="permission-mode-status is-active" role="status">
                  <span>
                    {newRoom ? "Starts for " : "On for "}
                    {writerNames ? <strong>{writerNames}</strong> : "all writers"}
                    {newRoom ? " when the room opens." : " until revoke or restart."}
                  </span>
                  {onRevokeFullAccess && (
                    <button type="button" className="btn small" role="menuitem" tabIndex={-1}
                      aria-describedby={fullAccessTurn ? "revoke-full-access-note" : undefined} onClick={() => { close(); onRevokeFullAccess(); }}>
                      Revoke Full access
                    </button>
                  )}
                  {onRevokeFullAccess && fullAccessTurn && (
                    <span id="revoke-full-access-note">Stops the running turn.</span>
                  )}
                </div>
              )}
              {PERMISSION_MODES.map(({ value: mode, label: modeLabel, description }) => {
                const unavailable = unavailableReason(mode);
                return (
                  <button key={mode} type="button" className="permission-mode-option" role="menuitemradio"
                    aria-checked={value === mode} aria-disabled={!!unavailable} tabIndex={-1}
                    onClick={() => {
                      if (unavailable) return;
                      selectMode(mode);
                    }}>
                    <span className="permission-mode-name">
                      {modeLabel}{value === mode && <span aria-hidden="true">✓</span>}
                    </span>
                    <span>{describeMode(mode, description)}</span>
                  </button>
                );
              })}
            </>
          )}
        </div>
      )}
    </div>
  );
}
