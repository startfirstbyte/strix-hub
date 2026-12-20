import { useEffect, useRef } from "react";
import type { ProviderUsage, UsageWindow } from "../../lib/api";
import { Icon } from "../../lib/icons";
import type { useProviderUsage } from "../../stores/providerUsage";
import type { useRoomUsage } from "../../stores/roomUsage";
import RoomUsageSection from "./RoomUsageSection";
import { clockTime, hasReset, resetText, usageLevel, windowName } from "./usage";

type UsageEntry = ReturnType<typeof useProviderUsage>["entries"][number];

/** The account limits of every provider, side by side, and the tokens this room used. */
export default function UsagePopover(props: {
  usage: ReturnType<typeof useProviderUsage>;
  roomUsage: ReturnType<typeof useRoomUsage>;
  now: number;
  onClose: (returnFocus?: boolean) => void;
  onOpenConnections: () => void;
}) {
  const { usage, roomUsage, now, onClose, onOpenConnections } = props;
  const { entries, fetching, refresh } = usage;
  const dialogRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    dialogRef.current?.focus();
  }, []);

  useEffect(() => {
    function onKeyDown(e: KeyboardEvent) {
      if (e.key !== "Escape" || e.defaultPrevented) return;
      e.preventDefault();
      onClose(true);
    }
    document.addEventListener("keydown", onKeyDown);
    return () => document.removeEventListener("keydown", onKeyDown);
  }, [onClose]);

  return (
    <>
      <div className="backdrop" onClick={() => onClose(false)} />
      <div ref={dialogRef} id="usage-popover" tabIndex={-1} className="prov-pop usage-pop" role="dialog" aria-label="Provider usage">
        <div className="usage-head">
          <span className="prov-pop-title">Usage</span>
          <span className="usage-note" role="status">{headNote(entries, fetching)}</span>
          <button type="button" className={fetching ? "btn icon-btn-sm is-spinning" : "btn icon-btn-sm"}
            aria-label="Refresh usage" title="Refresh usage" aria-busy={fetching}
            onClick={() => { refresh(); void roomUsage.reload(); }}>
            {Icon.refresh(16)}
          </button>
        </div>
        {entries.map((entry) => (
          <ProviderSection key={entry.meta.id} entry={entry} now={now} onOpenConnections={onOpenConnections} />
        ))}
        <RoomUsageSection usage={roomUsage} />
      </div>
    </>
  );
}

function headNote(entries: UsageEntry[], fetching: boolean): string {
  if (fetching) return "Checking…";
  if (entries.some((entry) => entry.error || entry.usage?.status === "stale")) return "Refresh failed";
  const checked = entries.flatMap((entry) => (entry.usage?.status === "ok" ? [entry.usage.checked_at] : []));
  return checked.length ? `Updated ${clockTime(Math.min(...checked))}` : "";
}

function metaText(usage: ProviderUsage | undefined, error: Error | null): string | null {
  if (!usage) return error ? null : "Checking…";
  if (usage.status === "stale") return `Last read · ${clockTime(usage.checked_at)}`;
  return usage.plan;
}

function ProviderSection({ entry, now, onOpenConnections }: {
  entry: UsageEntry;
  now: number;
  onOpenConnections: () => void;
}) {
  const { meta, usage, error } = entry;
  return (
    <div className="usage-provider" role="group" aria-label={meta.title}>
      <div className="usage-name">
        <span className={`pdot-sm ${meta.dotClass}`} />
        {meta.title}
        <span className="usage-meta">{metaText(usage, error)}</span>
      </div>
      {!usage && !error && (
        <>
          <div className="usage-skeleton" />
          <div className="usage-skeleton" />
        </>
      )}
      {!usage && error && <div className="usage-note">Could not read usage: {String(error)}</div>}
      {usage?.message && <div className="usage-note">{usage.message}</div>}
      {usage?.status === "signed_out" && (
        <div>
          <button type="button" className="btn-sm" onClick={onOpenConnections}>Open Connections</button>
        </div>
      )}
      {usage?.groups.map((group) => (
        <div key={group.name ?? ""} className="usage-windows">
          {group.name && <div className="usage-group">{group.name}</div>}
          {group.windows.map((window) => (
            <WindowRow key={window.window_minutes} window={window} now={now} />
          ))}
          {group.note && <div className="usage-note">{group.note}</div>}
        </div>
      ))}
    </div>
  );
}

function WindowRow({ window, now }: { window: UsageWindow; now: number }) {
  const name = windowName(window.window_minutes);
  const expired = hasReset(window, now);
  const level = expired ? null : usageLevel(window.used_percent);
  const reset = resetText(window, now);
  return (
    <div className={level ? `usage-row is-${level}` : "usage-row"}>
      <span>{name}</span>
      {expired ? (
        <span className="meter" />
      ) : (
        <span className="meter" role="meter" aria-label={`${name} limit used`} aria-valuemin={0} aria-valuemax={100}
          aria-valuenow={window.used_percent}>
          <i style={{ width: `${window.used_percent}%` }} />
        </span>
      )}
      <span className="usage-value">{expired ? "—" : `${window.used_percent}% used`}</span>
      {reset && <span className="usage-reset">{reset}</span>}
    </div>
  );
}
