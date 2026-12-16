import { hub, type CliInfo, type Label, type Member, type RoomInfo } from "../../lib/api";
import { Icon } from "../../lib/icons";
import { PROVIDERS } from "../../lib/providers";
import LabelPicker from "../providers/LabelPicker";
import ModelEffortControls from "./ModelEffortControls";
import ProviderItem, { focusRow } from "./ProviderItem";
import type { useProviderChanges } from "./useProviderChanges";

const EFFORT_SUFFIX = /^(.+)-(low|medium|high|xhigh|max)$/;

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

function memberSummary(m: Member, cli: CliInfo | undefined): string {
  const names = m.labels.map((l) => l.name);
  const labels = names.length === 0
    ? "No labels"
    : names.slice(0, 2).join(" · ") + (names.length > 2 ? ` +${names.length - 2}` : "");
  // agy puts the effort in the model name; a Codex name such as "…-codex-max" is the model itself.
  const family = m.app === "codex" ? undefined : EFFORT_SUFFIX.exec(m.model ?? "")?.[1];
  const defaultModel = cli?.default_model ? `${cli.default_model} (default)` : "Default model";
  const model = family ?? m.model ?? defaultModel;
  return `${labels} · ${model}`;
}

export default function ProviderMemberItem(props: {
  room: RoomInfo;
  member: Member;
  allLabels: Label[];
  cliOf: (provider: (typeof PROVIDERS)[number]["id"]) => CliInfo | undefined;
  refreshing: boolean;
  onRefreshModels: () => void;
  waitingPermissionIds?: ReadonlySet<number>;
  changes: ReturnType<typeof useProviderChanges>;
  open: boolean;
  onToggle: () => void;
  onLeaving: () => void;
}) {
  const { room, member, changes, open } = props;
  const { busy, run } = changes;
  const meta = PROVIDERS.find((item) => item.app === member.app);
  const name = meta?.title ?? member.label;
  const status = memberStatus(member, props.waitingPermissionIds);
  const wakeError = member.status === "working" ? null : member.wake_error;
  const showResume = member.status === "offline" || member.asleep || Boolean(wakeError);

  return (
    <ProviderItem
      app={member.app}
      name={name}
      summary={wakeError ?? memberSummary(member, meta && props.cliOf(meta.id))}
      summaryError={Boolean(wakeError)}
      master={member.master}
      open={open}
      onToggle={props.onToggle}
      status={
        <span className={status.className}>
          {status.spinning && Icon.spinner(12)}
          {status.label}
        </span>
      }
    >
      <LabelPicker
        compact
        allLabels={props.allLabels}
        selectedIds={member.labels.map((l) => l.id)}
        providerName={name}
        disabled={busy}
        onToggle={(id) => changes.toggleLabel(member.id, id)}
        onLabelCreated={(label) => changes.assignLabel(member.id, label.id)}
      />

      {member.launched && meta && (
        <ModelEffortControls
          compact
          provider={meta.id}
          model={member.model}
          commitModelOnBlur
          effort={member.effort}
          cli={props.cliOf(meta.id)}
          refreshing={props.refreshing}
          disabled={busy}
          onRefresh={props.onRefreshModels}
          onChange={(model, effort) => {
            if ((member.model ?? null) === model && (member.effort ?? null) === effort) return;
            changes.updateModel(member.id, model, effort);
          }}
        />
      )}

      <div className="prov-actions">
        {!member.master && (
          <button type="button" className="btn-sm" disabled={busy || member.observer}
            onClick={(e) => {
              focusRow(e.currentTarget);
              run(() => hub.setMaster(room.code, member.id));
            }}>
            {Icon.star(13)}
            Make Master
          </button>
        )}
        {showResume && (
          <button type="button" className="btn-sm" disabled={busy}
            onClick={(e) => {
              focusRow(e.currentTarget);
              run(() => hub.resume(member.id));
            }}>
            {Icon.play(13)}
            Resume
          </button>
        )}
        {member.launched && (
          // Icon only next to Resume, so that the row does not wrap.
          <button type="button" className="btn-sm" disabled={busy} aria-label="Restart" title="Restart"
            onClick={(e) => {
              focusRow(e.currentTarget);
              run(() => hub.restart(member.id));
            }}>
            {Icon.refresh(13)}
            {!showResume && "Restart"}
          </button>
        )}
        <span className="grow" />
        <button type="button" className="btn-sm is-danger" disabled={busy}
          onClick={() => {
            props.onLeaving();
            run(() => hub.remove(member.id));
          }}>
          Remove
        </button>
      </div>
    </ProviderItem>
  );
}
