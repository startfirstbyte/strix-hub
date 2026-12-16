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

  /** The row that held focus is about to go away, so keep focus in the dialog for Escape. */
  function settle() {
    setOpenKey(null);
    dialogRef.current?.focus();
  }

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
        onKeyDown={(e) => {
          if (e.key === "Escape" && !e.defaultPrevented) {
            e.preventDefault();
            onClose(true);
          }
        }}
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
            onRemoved={settle}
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
            onAdded={settle}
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
