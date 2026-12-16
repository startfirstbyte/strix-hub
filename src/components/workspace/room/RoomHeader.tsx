import type { Env, Member } from "../../../lib/api";
import { Icon } from "../../../lib/icons";
import EnvPopover from "../../inspector/EnvPopover";
import ProviderMenuButton, { type ProviderMenuButtonProps } from "./ProviderMenuButton";

/** Dots on the branch button: red when PR is CI, yellow when running. */
function prDot(env: Env | null): string | null {
  const open = env?.prs.filter((p) => p.state === "open" || p.state === "draft") ?? [];
  if (open.some((p) => p.checks === "fail" || p.conflict)) return "var(--err)";
  if (open.some((p) => p.checks === "pending")) return "var(--warn)";
  return null;
}

type RoomHeaderProps = ProviderMenuButtonProps & {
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
  const { info, setPopover, setEnvOpen } = providers;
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
      {isLabels && <ProviderMenuButton {...providers} />}
      <div className="head-actions">
        <button className="btn icon-btn-sm" aria-haspopup="dialog" aria-expanded={envOpen}
          aria-label={`Environment and changes${branch ? `: ${branch}` : ""}`}
          title={branch ? `${branch}${dot === "var(--err)" ? ", a PR needs attention" : ""}` : "Environment and changes"}
          onClick={() => {
            setPopover(false);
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
              if (isLabels) setPopover(true);
              else onOpenDialog("members");
            }}
            onRoles={() => { setEnvOpen(false); onOpenRoles(); }}
          />
        )}
      </div>
    </div>
  );
}
