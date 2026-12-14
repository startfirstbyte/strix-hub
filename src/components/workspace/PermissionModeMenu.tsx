import { useEffect, useRef, useState } from "react";
import type { Member, PermissionModeMessages, RoomPermissionMode } from "../../lib/api";

const MODES = [
  { value: "plan", label: "Plan", description: "Explores and proposes a plan. Switch to Auto and send a follow-up to implement it." },
  { value: "auto", label: "Auto", description: "Writers edit and run in the sandbox. Actions outside the sandbox ask in chat." },
  { value: "full_access", label: "Full access", description: "Skips Strix command approvals for one writer session." },
] as const;

type MenuMode = (typeof MODES)[number]["value"];

function formatModeLabel(mode: RoomPermissionMode | null | undefined, fullAccessMember?: Member | null): string {
  switch (mode) {
    case "plan":
      return "Plan";
    case "auto":
      return "Auto";
    case "full_access":
      return fullAccessMember ? `Full access · ${fullAccessMember.label}` : "Full access (session)";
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
  baseMode?: RoomPermissionMode | null;
  fullAccessSession?: boolean;
  fullAccessMember?: Member | null;
  fullAccessWriters?: Member[];
  limits?: PermissionModeMessages;
  notices?: PermissionModeMessages;
  saving: boolean;
  working: boolean;
  error: string | null;
  onSelect: (mode: "plan" | "auto") => void;
  onGrantFullAccess?: (memberId: number) => void;
  onRevokeFullAccess?: () => void;
}

export default function PermissionModeMenu({
  value,
  baseMode,
  fullAccessSession,
  fullAccessMember,
  fullAccessWriters = [],
  limits,
  notices,
  saving,
  onSelect,
  onGrantFullAccess,
  onRevokeFullAccess,
}: PermissionModeMenuProps) {
  const [open, setOpen] = useState(false);
  const [confirmingFullAccess, setConfirmingFullAccess] = useState(false);
  const [selectedWriterId, setSelectedWriterId] = useState<number | null>(null);
  const container = useRef<HTMLDivElement>(null);
  const trigger = useRef<HTMLButtonElement>(null);
  const options = useRef<HTMLDivElement>(null);

  const fullAccessActive = value === "full_access" || Boolean(fullAccessSession);
  const effectiveBase = baseMode !== undefined ? baseMode : (value === "full_access" ? "auto" : value);
  const isLegacy = value === "manual" || value === "accept_edits" || value === null;
  const label = formatModeLabel(value, fullAccessMember);
  const baseLabel = formatModeLabel(effectiveBase);
  const activeWriter = selectedWriterId !== null
    ? fullAccessWriters.find((w) => w.id === selectedWriterId) ?? null
    : null;
  const writerLostEligibility = confirmingFullAccess && activeWriter === null;

  useEffect(() => {
    if (!open) {
      setConfirmingFullAccess(false);
      setSelectedWriterId(null);
      return;
    }
    if (confirmingFullAccess) {
      const target = options.current?.querySelector<HTMLElement>(".permission-mode-select, .permission-mode-cancel");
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
    setSelectedWriterId(null);
    setOpen(false);
    trigger.current?.focus();
  }

  function unavailableReason(mode: MenuMode): string | undefined {
    const limitMessage = limits?.[mode]?.join(" ");
    if (limitMessage) return limitMessage;
    if (mode === "full_access") {
      if (effectiveBase === "plan" || value === "plan") {
        return "Switch to Auto before enabling Full access.";
      }
      if (!fullAccessActive && fullAccessWriters.length === 0) {
        return "No eligible writer session is available for Full access.";
      }
    }
    return undefined;
  }

  function selectMode(mode: MenuMode) {
    if (mode === "full_access") {
      if (fullAccessActive) {
        close();
        return;
      }
      setSelectedWriterId(fullAccessWriters[0]?.id ?? null);
      setConfirmingFullAccess(true);
      return;
    }
    close();
    if (value !== mode) onSelect(mode);
  }

  function confirmGrant() {
    if (activeWriter === null) return;
    const memberId = activeWriter.id;
    close();
    onGrantFullAccess?.(memberId);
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
              {writerLostEligibility && (
                <div className="permission-mode-status" role="alert">
                  {fullAccessWriters.length > 0
                    ? "The selected writer is no longer eligible for Full access. Choose another writer or cancel."
                    : "No eligible writer session is available for Full access."}
                </div>
              )}
              {fullAccessWriters.length > 1 || (writerLostEligibility && fullAccessWriters.length > 0) ? (
                <label className="permission-mode-field">
                  <span>Writer session</span>
                  <select className="permission-mode-select" value={activeWriter ? String(activeWriter.id) : ""}
                    onChange={(event) => {
                      const next = Number(event.target.value);
                      setSelectedWriterId(Number.isFinite(next) && event.target.value !== "" ? next : null);
                    }}>
                    {activeWriter === null && <option value="" disabled>Select a writer…</option>}
                    {fullAccessWriters.map((writer) => (
                      <option key={writer.id} value={writer.id}>{writer.label} ({writer.app})</option>
                    ))}
                  </select>
                </label>
              ) : activeWriter && (
                <div className="permission-mode-target">
                  Writer: <strong>{activeWriter.label}</strong> ({activeWriter.app})
                </div>
              )}
              <p className="permission-mode-note">
                Applies only to this writer&apos;s current session and bypasses Strix command approval cards. Revoking cancels an active Full access turn and returns to {baseLabel}.
              </p>
              <div className="permission-mode-actions">
                <button type="button" className="btn small permission-mode-cancel" onClick={() => setConfirmingFullAccess(false)}>Cancel</button>
                <button type="button" className="btn small pri" disabled={activeWriter === null} onClick={confirmGrant}>
                  Enable Full access
                </button>
              </div>
            </div>
          ) : (
            <>
              <div className="permission-mode-title">Permission mode</div>
              {isLegacy && (
                <div className="permission-mode-status" role="note">
                  {label} stays active until you choose Plan or Auto.
                </div>
              )}
              {fullAccessActive && (
                <div className="permission-mode-status is-active" role="status">
                  <span>
                    Active for <strong>{fullAccessMember?.label ?? "writer"}</strong> (this session). Returns to {baseLabel} on revoke, restart, or session change.
                  </span>
                  {onRevokeFullAccess && (
                    <button type="button" className="btn small" role="menuitem" tabIndex={-1} onClick={() => { close(); onRevokeFullAccess(); }}>
                      Revoke Full access
                    </button>
                  )}
                </div>
              )}
              {MODES.map(({ value: mode, label: modeLabel, description }) => {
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
                    {notices?.[mode]?.map((notice) => <span key={notice}>{notice}</span>)}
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
