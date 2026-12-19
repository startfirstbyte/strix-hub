import { useRef, type Dispatch, type SetStateAction } from "react";
import type { Member, RoomDetail } from "../../../lib/api";
import { Icon, ProviderBadge } from "../../../lib/icons";
import { PROVIDERS } from "../../../lib/providers";
import ProvidersMenuPopover from "../../inspector/ProvidersMenuPopover";
import type { useProviderChanges } from "../../inspector/useProviderChanges";
import type { HeaderPopover } from "./headerPopover";
import UsageButton from "./UsageButton";

export type ProviderMenuButtonProps = {
  info: RoomDetail["room"] | undefined;
  activeAgents: Member[];
  waitingPermissionIds: Set<number>;
  providerChanges: ReturnType<typeof useProviderChanges>;
  open: HeaderPopover | null;
  setOpen: Dispatch<SetStateAction<HeaderPopover | null>>;
  onOpenConnections: () => void;
};

/** The header button of a label room: a stack of its providers that opens the provider menu. */
export default function ProviderMenuButton(props: ProviderMenuButtonProps) {
  const { info, activeAgents, waitingPermissionIds, providerChanges, open, setOpen, onOpenConnections } = props;
  const popover = open === "providers";
  const buttonRef = useRef<HTMLButtonElement>(null);
  const missing = PROVIDERS.filter((meta) => !activeAgents.some((m) => m.app === meta.app));
  const failed = activeAgents.some((m) => m.wake_error && m.status !== "working");
  const waiting = activeAgents.some((m) => waitingPermissionIds.has(m.id));
  const names = activeAgents.map((m) => `${m.label}${m.master ? " (Master)" : ""}`).join(", ") || "none";
  const label = [
    `Providers: ${names}`,
    missing.length > 0 && `not added: ${missing.map((m) => m.title).join(", ")}`,
    waiting && "one needs you",
    failed && "one failed to wake",
  ].filter(Boolean).join(". ");

  function close(returnFocus = false) {
    setOpen(null);
    if (returnFocus) queueMicrotask(() => buttonRef.current?.focus());
  }

  return (
    <div className="header-providers" role="group" aria-label="Providers in this room">
      <button
        ref={buttonRef}
        type="button"
        className="compact-pill prov-stack"
        aria-haspopup="dialog"
        aria-expanded={popover}
        aria-label={label}
        title={label}
        onClick={() => setOpen((current) => (current === "providers" ? null : "providers"))}
      >
        {activeAgents.map((m) => (
          <span key={m.id} className="prov-stack-item">
            <ProviderBadge name={m.app} />
          </span>
        ))}
        {missing.length > 0 && <span className="prov-stack-item is-add">{Icon.plus(12)}</span>}
        {Icon.chevronDown(12)}
        {(failed || waiting) && <span className={failed ? "dot-sm is-err" : "dot-sm"} />}
      </button>
      <UsageButton code={info?.code} open={open === "usage"} setOpen={setOpen} onOpenConnections={onOpenConnections} />
      {popover && info && (
        <ProvidersMenuPopover
          room={info}
          members={activeAgents}
          waitingPermissionIds={waitingPermissionIds}
          changes={providerChanges}
          onClose={close}
        />
      )}
    </div>
  );
}
