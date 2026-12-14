import { useRef, type Dispatch, type SetStateAction } from "react";
import type { Env, Member, RoomDetail } from "../../../lib/api";
import { Icon } from "../../../lib/icons";
import { PROVIDERS } from "../../../lib/providers";
import EnvPopover from "../../inspector/EnvPopover";
import ProvidersMenuPopover from "../../inspector/ProvidersMenuPopover";
import AddProviderPopover from "../../inspector/AddProviderPopover";
import type { useProviderChanges } from "../../inspector/useProviderChanges";

export type HeaderPopover = null | "providers" | "add";

/** Dots on the branch button: red when PR is CI, yellow when running. */
function prDot(env: Env | null): string | null {
  const open = env?.prs.filter((p) => p.state === "open" || p.state === "draft") ?? [];
  if (open.some((p) => p.checks === "fail" || p.conflict)) return "var(--err)";
  if (open.some((p) => p.checks === "pending")) return "var(--warn)";
  return null;
}

type ProviderControlsProps = {
  info: RoomDetail["room"] | undefined;
  activeAgents: Member[];
  waitingPermissionIds: Set<number>;
  providerChanges: ReturnType<typeof useProviderChanges>;
  popover: HeaderPopover;
  setPopover: Dispatch<SetStateAction<HeaderPopover>>;
  setEnvOpen: (open: boolean) => void;
};

/** Add-provider and provider-list controls of a label room. */
function ProviderControls({ info, activeAgents, waitingPermissionIds, providerChanges, popover, setPopover, setEnvOpen }: ProviderControlsProps) {
  const providersBtnRef = useRef<HTMLButtonElement>(null);
  const addBtnRef = useRef<HTMLButtonElement>(null);
  const missingProviders = PROVIDERS.filter((meta) => !activeAgents.some((m) => m.app === meta.app));
  const addProviderLabel = missingProviders.length === 1 ? `+ ${missingProviders[0].title}` : "+ Provider";
  const providersSummary = activeAgents
    .map((m) => `${m.label}${m.master ? " ★" : ""} · ${m.labels?.length ? m.labels.map((l) => l.name).join(" · ") : "No labels"}`)
    .join(" / ");

  function closePopover(which: "providers" | "add", returnFocus: boolean | "providers" | "add" = false) {
    setPopover(null);
    if (!returnFocus) return;
    const preferred = returnFocus === "providers"
      ? providersBtnRef.current
      : returnFocus === "add"
        ? addBtnRef.current
        : which === "providers"
          ? providersBtnRef.current
          : addBtnRef.current;
    const fallback = which === "providers" ? addBtnRef.current : providersBtnRef.current;
    queueMicrotask(() => {
      const target = preferred?.isConnected ? preferred : fallback;
      target?.focus();
    });
  }

  return (
    <>
      <div className="header-add">
        {missingProviders.length > 0 && (
          <button
            ref={addBtnRef}
            type="button"
            className="compact-add-pill"
            aria-haspopup="dialog"
            aria-expanded={popover === "add"}
            onClick={() => {
              setEnvOpen(false);
              setPopover((cur) => (cur === "add" ? null : "add"));
            }}
          >
            {addProviderLabel}
          </button>
        )}
        {popover === "add" && info && missingProviders.length > 0 && (
          <AddProviderPopover
            room={info}
            missingProviders={missingProviders}
            changes={providerChanges}
            onClose={(rf) => closePopover("add", rf)}
          />
        )}
      </div>
      <div className="header-providers" role="group" aria-label="Providers in this room">
        {activeAgents.length > 0 && (
          <button
            ref={providersBtnRef}
            type="button"
            className="compact-pill"
            aria-haspopup="dialog"
            aria-expanded={popover === "providers"}
            title={providersSummary}
            onClick={() => {
              setEnvOpen(false);
              setPopover((cur) => (cur === "providers" ? null : "providers"));
            }}
          >
            Providers <span className="provider-count">{activeAgents.length}</span>
            {Icon.chevronDown(14)}
          </button>
        )}
        {popover === "providers" && info && activeAgents.length > 0 && (
          <ProvidersMenuPopover
            room={info}
            members={activeAgents}
            waitingPermissionIds={waitingPermissionIds}
            changes={providerChanges}
            onClose={(rf) => closePopover("providers", rf)}
          />
        )}
      </div>
    </>
  );
}

type RoomHeaderProps = ProviderControlsProps & {
  code: string;
  isLabels: boolean;
  agents: Member[];
  env: { data: Env | null; reload: () => Promise<unknown> };
  envOpen: boolean;
  canvasOpen: boolean;
  onToggleCanvas: () => void;
  onOpenDialog: (dialog: "members" | "invite") => void;
  onOpenRoles: () => void;
};

/** Room controls, portaled by Room into the shared window header. */
export default function RoomHeader({ code, isLabels, agents, env, envOpen, canvasOpen, onToggleCanvas, onOpenDialog, onOpenRoles, ...providers }: RoomHeaderProps) {
  const { info, activeAgents, setPopover, setEnvOpen } = providers;
  const dot = prDot(env.data);
  const branch = env.data?.git?.branch;

  return (
    <div className={isLabels ? "room-head is-labels" : "room-head"} data-tauri-drag-region="">
      <div className="room-crumb" data-tauri-drag-region="">
        <span className="crumb-folder" data-tauri-drag-region="" title={info?.folder ?? info?.project ?? "No folder"}>
          {info?.project ?? "No folder"}
        </span>
        <span className="crumb-sep" data-tauri-drag-region="" aria-hidden="true">/</span>
        {isLabels ? (
          <h1 className="crumb-title" data-tauri-drag-region="" title={info?.name ?? "…"}>{info?.name ?? "…"}</h1>
        ) : (
          <div className="row" data-tauri-drag-region="" style={{ gap: 8, minWidth: 0, flex: 1 }}>
            <h1 className="crumb-title" data-tauri-drag-region="" style={{ flex: "0 1 auto" }} title={info?.name ?? "…"}>{info?.name ?? "…"}</h1>
            <button className="btn-sm" onClick={() => onOpenDialog("members")}>
              {agents.length} {agents.length === 1 ? "agent" : "agents"}
            </button>
            {(info?.pending_permissions ?? 0) > 0 && (
              <span className="chip">{info?.pending_permissions} waiting for permission</span>
            )}
          </div>
        )}
      </div>
      {isLabels && <ProviderControls {...providers} />}
      <div className="head-actions">
        <button className="btn icon-btn-sm" aria-haspopup="dialog" aria-expanded={envOpen}
          aria-label={`Environment and changes${branch ? `: ${branch}` : ""}`}
          title={branch ? `${branch}${dot === "var(--err)" ? ", a PR needs attention" : ""}` : "Environment and changes"}
          onClick={() => {
            setPopover(null);
            setEnvOpen(!envOpen);
          }}>
          {Icon.branch(16)}
          {dot && <span className="dot-sm" style={{ background: dot }} />}
        </button>
        <button className="btn icon-btn-sm" aria-pressed={canvasOpen} aria-label={canvasOpen ? "Close canvas" : "Open canvas"}
          title={canvasOpen ? "Close canvas" : "Open canvas"} onClick={onToggleCanvas}>
          {Icon.canvas(16)}
        </button>
        {!isLabels && (
          <button className="pri icon-btn-sm"
            aria-label="Add agent" title="Add agent" onClick={() => onOpenDialog("invite")}>
            {Icon.addAgent(16)}
          </button>
        )}
        {envOpen && (
          <EnvPopover
            code={code}
            env={env.data}
            projectId={env.data?.project_id ?? info?.project_id ?? null}
            isLabels={isLabels}
            onReload={async () => { await env.reload(); }}
            onClose={() => setEnvOpen(false)}
            onMembers={() => {
              setEnvOpen(false);
              if (isLabels) setPopover(activeAgents.length > 0 ? "providers" : "add");
              else onOpenDialog("members");
            }}
            onRoles={() => { setEnvOpen(false); onOpenRoles(); }}
          />
        )}
      </div>
    </div>
  );
}
