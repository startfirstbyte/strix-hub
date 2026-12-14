import { useEffect, useRef, useState } from "react";
import { useQuery } from "@tanstack/react-query";
import { hub, type Member, type RoomInfo } from "../../lib/api";
import { Icon } from "../../lib/icons";
import { PROVIDERS } from "../../lib/providers";
import { labelListOptions } from "../../stores/libraryQueries";
import LabelPicker from "../providers/LabelPicker";
import ModelEffortControls from "./ModelEffortControls";
import { useProviderCatalog } from "./useProviderCatalog";
import type { useProviderChanges } from "./useProviderChanges";

const EFFORT_SUFFIX = /^(.+)-(low|medium|high|xhigh|max)$/;
const EFFORT_LABEL: Record<string, string> = {
  low: "Low",
  medium: "Med",
  high: "High",
  xhigh: "XHigh",
  max: "Max",
};

function memberStatus(
  m: Member,
  waitingPermissionIds?: ReadonlySet<number>,
): { label: string; className: string; spinning?: boolean } {
  if (waitingPermissionIds?.has(m.id)) {
    return { label: "Needs you", className: "member-state-sm is-ask" };
  }
  if (m.status === "working") {
    return { label: "Working", className: "member-state-sm is-on", spinning: true };
  }
  if (m.wake_error) {
    return { label: "Wake failed", className: "member-state-sm is-err" };
  }
  if (m.status === "offline") {
    return { label: "Offline", className: "member-state-sm is-err" };
  }
  return { label: "Idle", className: "member-state-sm" };
}

function formatModelSummary(model: string | null, effort: string | null): string {
  const hit = model ? EFFORT_SUFFIX.exec(model) : null;
  const family = hit ? hit[1] : model || "Default";
  const level = hit ? hit[2] : effort;
  const effortText = level ? (EFFORT_LABEL[level] ?? level) : "Default";
  return `${family} · ${effortText}`;
}

export default function ProvidersMenuPopover(props: {
  room: RoomInfo;
  members: Member[];
  waitingPermissionIds?: ReadonlySet<number>;
  changes: ReturnType<typeof useProviderChanges>;
  onClose: (returnFocus?: boolean | "add") => void;
}) {
  const { room, members, waitingPermissionIds, changes, onClose } = props;
  const { busy, run } = changes;
  const { data: allLabels = [], error: labelsError } = useQuery(labelListOptions);
  const { clis, refreshing, error: catalogError, refresh } = useProviderCatalog();

  const [selectedId, setSelectedId] = useState<number | null>(
    () => members.find((m) => m.master)?.id ?? members[0]?.id ?? null,
  );
  const [modelExpanded, setModelExpanded] = useState(false);
  const activeTabRef = useRef<HTMLButtonElement>(null);

  useEffect(() => {
    activeTabRef.current?.focus();
  }, []);

  const selected = members.find((m) => m.id === selectedId) ?? members.find((m) => m.master) ?? members[0] ?? null;
  if (!selected) return null;

  const meta = PROVIDERS.find((item) => item.app === selected.app);
  const displayName = meta?.title ?? selected.label;
  const dotClass = meta?.dotClass ?? "c-agy";
  const cli = meta ? clis[meta.id] : undefined;
  const st = memberStatus(selected, waitingPermissionIds);
  const showResume =
    selected.status === "offline" ||
    selected.asleep ||
    (Boolean(selected.wake_error) && selected.status !== "working");
  const error = labelsError ?? catalogError;

  return (
    <>
      <div className="backdrop" onClick={() => onClose(false)} />
      <div
        id="providers-menu"
        tabIndex={-1}
        className="prov-pop"
        role="dialog"
        aria-label="Room providers"
        onKeyDown={(e) => {
          if (e.key === "Escape" && !e.defaultPrevented) {
            e.preventDefault();
            onClose(true);
          }
        }}
      >
        <div className="seg-sm provider-switch" role="group" aria-label="Select provider">
          {members.map((m) => {
            const tabMeta = PROVIDERS.find((item) => item.app === m.app);
            const active = m.id === selected.id;
            return (
              <button
                key={m.id}
                ref={active ? activeTabRef : undefined}
                type="button"
                aria-pressed={active}
                onClick={() => {
                  setSelectedId(m.id);
                  setModelExpanded(false);
                }}
              >
                {m.master && <span aria-label="Master">★ </span>}
                {tabMeta?.title ?? m.label}
              </button>
            );
          })}
        </div>

        <div className="prov-pop-head">
          <span className={`pdot-sm ${dotClass}`} aria-hidden="true" />
          <span className="prov-pop-title">{displayName}</span>
          <button
            type="button"
            role="radio"
            className="master-pill-sm"
            aria-checked={selected.master}
            disabled={busy || selected.observer}
            onClick={() => {
              if (!selected.master) run(() => hub.setMaster(room.code, selected.id));
            }}
          >
            {Icon.star(12, selected.master)}
            {selected.master ? "Master" : "Make Master"}
          </button>
          <span className="grow" />
          <span className={st.className} title={selected.wake_error ?? undefined}>
            {st.spinning && Icon.spinner(12)}
            {st.label}
          </span>
        </div>

        {selected.wake_error && selected.status !== "working" && (
          <p className="xs err" style={{ margin: 0 }}>
            {selected.wake_error}
          </p>
        )}

        <div className="prov-pop-sec">
          <div className="prov-pop-label">
            <span>Labels</span>
          </div>
          <LabelPicker
            compact
            key={selected.id}
            allLabels={allLabels}
            selectedIds={selected.labels.map((l) => l.id)}
            providerName={displayName}
            disabled={busy}
            onToggle={(id) => changes.toggleLabel(selected.id, id)}
            onLabelCreated={(label) => changes.assignLabel(selected.id, label.id)}
          />
        </div>

        {selected.launched && meta && (
          <div className="prov-pop-sec">
            <button
              type="button"
              className="prov-pop-toggle"
              aria-expanded={modelExpanded}
              onClick={() => setModelExpanded((open) => !open)}
            >
              <span>Model &amp; effort</span>
              <span className="muted">
                {formatModelSummary(selected.model, selected.effort)} {modelExpanded ? "⌃" : "⌄"}
              </span>
            </button>
            {modelExpanded && (
              <ModelEffortControls
                compact
                provider={meta.id}
                model={selected.model}
                commitModelOnBlur
                effort={selected.effort}
                cli={cli}
                refreshing={refreshing}
                disabled={busy}
                onRefresh={() => void refresh(true)}
                onChange={(nextModel, nextEffort) => {
                  if ((selected.model ?? null) === nextModel && (selected.effort ?? null) === nextEffort) return;
                  changes.updateModel(selected.id, nextModel, nextEffort);
                }}
              />
            )}
          </div>
        )}

        {error && (
          <p className="xs err" role="alert" style={{ margin: 0 }}>
            {String(error)}
          </p>
        )}
        {changes.error && (
          <p className="xs err" role="alert" style={{ margin: 0 }}>
            {changes.error}
          </p>
        )}
        {changes.retry && (
          <button type="button" className="btn-sm" onClick={changes.retry}>
            Reload room
          </button>
        )}

        <div className="prov-pop-foot">
          {showResume && (
            <button
              type="button"
              className="btn-sm"
              disabled={busy}
              onClick={() => run(() => hub.resume(selected.id))}
            >
              {Icon.play(13)}
              Resume
            </button>
          )}
          {selected.launched && (
            <button
              type="button"
              className="btn-sm"
              disabled={busy}
              onClick={() => run(() => hub.restart(selected.id))}
            >
              {Icon.refresh(13)}
              Restart
            </button>
          )}
          <span className="grow" />
          <button
            type="button"
            className="btn-sm is-danger"
            disabled={busy}
            onClick={() =>
              run(async () => {
                await hub.remove(selected.id);
                if (members.length === 1) onClose("add");
              })
            }
          >
            {Icon.x(13)}
            Remove
          </button>
        </div>
      </div>
    </>
  );
}
