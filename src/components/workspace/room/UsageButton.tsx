import { useEffect, useRef, useState, type Dispatch, type SetStateAction } from "react";
import { Icon } from "../../../lib/icons";
import { useProviderUsage } from "../../../stores/providerUsage";
import { useRoomUsage } from "../../../stores/roomUsage";
import { usageAlert } from "../../inspector/usage";
import UsagePopover from "../../inspector/UsagePopover";
import type { HeaderPopover } from "./headerPopover";

/** Countdowns and passed resets move with the clock, not only with new reads. */
function useNow(intervalMs: number) {
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    const timer = setInterval(() => setNow(Date.now()), intervalMs);
    return () => clearInterval(timer);
  }, [intervalMs]);
  return now;
}

/** The header button that opens provider usage, marked when a limit is near or reached. */
export default function UsageButton({ code, open, setOpen, onOpenConnections }: {
  /** The room whose tokens the popover lists. */
  code: string | undefined;
  open: boolean;
  setOpen: Dispatch<SetStateAction<HeaderPopover | null>>;
  onOpenConnections: () => void;
}) {
  const buttonRef = useRef<HTMLButtonElement>(null);
  const usage = useProviderUsage();
  const roomUsage = useRoomUsage(code, open);
  const now = useNow(30_000);
  const alert = usageAlert(usage.entries.map(({ meta, usage: read }) => ({ title: meta.title, usage: read })), now);
  const label = alert ? `Usage, ${alert.text}` : "Usage";

  function close(returnFocus = false) {
    setOpen(null);
    if (returnFocus) queueMicrotask(() => buttonRef.current?.focus());
  }

  return (
    <>
      <button ref={buttonRef} type="button" className="btn icon-btn-sm usage-toggle" aria-haspopup="dialog"
        aria-expanded={open} aria-label={label} title={label}
        onClick={() => setOpen((current) => (current === "usage" ? null : "usage"))}>
        {Icon.gauge(16)}
        {alert && <span className={alert.level === "err" ? "dot-sm is-err" : "dot-sm"} />}
      </button>
      {open && <UsagePopover usage={usage} roomUsage={roomUsage} now={now} onClose={close} onOpenConnections={onOpenConnections} />}
    </>
  );
}
