import { useEffect, useRef, useState } from "react";
import type { Member, PermissionModeMessages, RoomPermissionMode } from "../../lib/api";
import { Icon } from "../../lib/icons";

export const PERMISSION_MODES = [
  { value: "auto", label: "Auto", description: "Edits run; risky actions are reviewed." },
  { value: "full_access", label: "Full access", description: "All writers run with the fewest limits." },
] as const;

type MenuMode = (typeof PERMISSION_MODES)[number]["value"];

function formatModeLabel(mode: RoomPermissionMode | null | undefined): string {
  switch (mode) {
    case "auto":
      return "Auto";
    case "full_access":
      return "Full access";
    case "manual":
      return "Manual (legacy)";
    case "accept_edits":
      return "Accept edits (legacy)";
    default:
      return "Legacy settings";
  }
}

export interface PermissionModeMenuProps {
  value: RoomPermissionMode | null;
  fullAccessSession?: boolean;
  fullAccessWriters?: Member[];
  limits?: PermissionModeMessages;
  saving: boolean;
  working: boolean;
  error: string | null;
  onSelect: (mode: "auto") => void;
  onGrantFullAccess?: () => void;
  onRevokeFullAccess?: () => void;
}

export default function PermissionModeMenu({
  value,
  fullAccessSession,
  fullAccessWriters = [],
  limits,
  saving,
  onSelect,
  onGrantFullAccess,
  onRevokeFullAccess,
}: PermissionModeMenuProps) {
  const [open, setOpen] = useState(false);
  const [confirmingFullAccess, setConfirmingFullAccess] = useState(false);
  const container = useRef<HTMLDivElement>(null);
  const trigger = useRef<HTMLButtonElement>(null);
  const options = useRef<HTMLDivElement>(null);

  const fullAccessActive = value === "full_access" || Boolean(fullAccessSession);
  const isLegacy = value === "manual" || value === "accept_edits" || value === null;
  const label = formatModeLabel(value);
  const hasEligibleWriters = fullAccessWriters.length > 0;
  const writerNames = fullAccessWriters.map((writer) => writer.label).join(", ");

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
    const limitMessage = limits?.[mode]?.join(" ");
    if (limitMessage) return limitMessage;
    if (mode === "full_access" && !fullAccessActive && !hasEligibleWriters) {
      return "No eligible writer is available for Full access.";
    }
    return undefined;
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
        aria-label={`Permission mode: ${label}`} aria-haspopup="menu" aria-expanded={open} aria-disabled={saving}
        onClick={() => { if (!saving) setOpen(!open); }}
        onKeyDown={(event) => {
          if (event.key === "ArrowDown" && !saving) {
            event.preventDefault();
            setOpen(true);
          }
        }}>
        {Icon.shield(14)}{saving ? "Saving…" : label}{Icon.chevronDown(10)}
      </button>
      {open && (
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
              <p className="permission-mode-note">
                Lasts until you revoke it or Strix restarts. Revoking stops running Full access turns.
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
                    On for {writerNames ? <strong>{writerNames}</strong> : "all writers"} until revoke or restart.
                  </span>
                  {onRevokeFullAccess && (
                    <button type="button" className="btn small" role="menuitem" tabIndex={-1} onClick={() => { close(); onRevokeFullAccess(); }}>
                      Revoke Full access
                    </button>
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
                    <span>{unavailable || description}</span>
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
