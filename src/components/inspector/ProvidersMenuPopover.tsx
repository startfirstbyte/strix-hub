import { useEffect, useRef, useState } from "react";
import { useQuery } from "@tanstack/react-query";
import type { Member, RoomInfo } from "../../lib/api";
import { PROVIDERS } from "../../lib/providers";
import { labelListOptions } from "../../stores/libraryQueries";
import AddProviderItem from "./AddProviderItem";
import ProviderMemberItem from "./ProviderMemberItem";
import { useProviderCatalog } from "./useProviderCatalog";
import type { useProviderChanges } from "./useProviderChanges";

/** Every provider of the room, and the ones that can still be added, as one list. */
export default function ProvidersMenuPopover(props: {
  room: RoomInfo;
  members: Member[];
  waitingPermissionIds?: ReadonlySet<number>;
  changes: ReturnType<typeof useProviderChanges>;
  onClose: (returnFocus?: boolean) => void;
}) {
  const { room, members, waitingPermissionIds, changes, onClose } = props;
  const { data: allLabels = [], error: labelsError } = useQuery(labelListOptions);
  const { clis, refreshing, error: catalogError, refresh } = useProviderCatalog();
  const missing = PROVIDERS.filter((meta) => !members.some((m) => m.app === meta.app));
  // An empty room has nothing to show, so its first provider starts open.
  const [openKey, setOpenKey] = useState<string | null>(() => (members.length === 0 ? (missing[0]?.id ?? null) : null));
  const dialogRef = useRef<HTMLDivElement>(null);
  const error = labelsError ?? catalogError;

  useEffect(() => {
    const dialog = dialogRef.current;
    (dialog?.querySelector<HTMLButtonElement>(".prov-line") ?? dialog)?.focus();
  }, []);

  function toggle(key: string) {
    setOpenKey((cur) => (cur === key ? null : key));
  }

  /** The row that holds focus is about to go away, so keep focus in the dialog. */
  function focusDialog() {
    dialogRef.current?.focus();
  }

  // On the document, so Escape still closes after a control that held focus was disabled or removed.
  // A nested popover stops the event or prevents its default before it gets here.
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
      <div
        ref={dialogRef}
        id="providers-menu"
        tabIndex={-1}
        className="prov-pop prov-menu"
        role="dialog"
        aria-label="Room providers"
      >
        {members.map((member) => (
          <ProviderMemberItem
            key={member.id}
            room={room}
            member={member}
            allLabels={allLabels}
            cliOf={(provider) => clis[provider]}
            refreshing={refreshing}
            onRefreshModels={() => void refresh(true)}
            waitingPermissionIds={waitingPermissionIds}
            changes={changes}
            open={openKey === `member-${member.id}`}
            onToggle={() => toggle(`member-${member.id}`)}
            onLeaving={focusDialog}
          />
        ))}
        {missing.map((provider) => (
          <AddProviderItem
            key={provider.id}
            room={room}
            provider={provider}
            allLabels={allLabels}
            cli={clis[provider.id]}
            refreshing={refreshing}
            onRefreshModels={() => void refresh(true)}
            changes={changes}
            open={openKey === provider.id}
            onToggle={() => toggle(provider.id)}
            onLeaving={focusDialog}
          />
        ))}

        {error && <p className="xs err" role="alert">{String(error)}</p>}
        {changes.error && <p className="xs err" role="alert">{changes.error}</p>}
        {changes.retry && (
          <button type="button" className="btn-sm" onClick={changes.retry}>
            Reload room
          </button>
        )}
      </div>
    </>
  );
}
