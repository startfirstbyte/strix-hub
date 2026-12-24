import type { Env } from "../../../lib/api";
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
  env: { data: Env | null; reload: () => Promise<unknown> };
  canvasOpen: boolean;
  onToggleCanvas: () => void;
};

/** Room controls, portaled by Room into the shared window header. */
export default function RoomHeader({ code, env, canvasOpen, onToggleCanvas, ...providers }: RoomHeaderProps) {
  const { info, open, setOpen } = providers;
  const envOpen = open === "env";
  const dot = prDot(env.data);
  const branch = env.data?.git?.branch;

  return (
    <div className="room-head" data-tauri-drag-region="">
      <div className="room-crumb" data-tauri-drag-region="">
        <span className="crumb-folder" data-tauri-drag-region="" title={info?.folder ?? info?.project ?? "No folder"}>
          {info?.project ?? "No folder"}
        </span>
        <span className="crumb-sep" data-tauri-drag-region="" aria-hidden="true">/</span>
        <h1 className="crumb-title" data-tauri-drag-region="" title={info?.name ?? "…"}>{info?.name ?? "…"}</h1>
        {info?.work_folder && (
          <span className={info.work_folder_missing ? "crumb-worktree is-missing" : "crumb-worktree"}
            data-tauri-drag-region="" title={branch ? `${branch}\n${info.work_folder}` : info.work_folder}>
            {info.work_folder_missing ? "Worktree not found" : "Worktree"}
          </span>
        )}
      </div>
      <ProviderMenuButton {...providers} />
      <div className="head-actions">
        <button className="btn icon-btn-sm" aria-haspopup="dialog" aria-expanded={envOpen}
          aria-label={`Environment and changes${branch ? `: ${branch}` : ""}`}
          title={branch ? `${branch}${dot === "var(--err)" ? ", a PR needs attention" : ""}` : "Environment and changes"}
          onClick={() => setOpen(envOpen ? null : "env")}>
          {Icon.branch(16)}
          {dot && <span className="dot-sm" style={{ background: dot }} />}
        </button>
        <button className="btn icon-btn-sm" aria-pressed={canvasOpen} aria-label={canvasOpen ? "Close canvas" : "Open canvas"}
          title={canvasOpen ? "Close canvas" : "Open canvas"} onClick={onToggleCanvas}>
          {Icon.canvas(16)}
        </button>
        {envOpen && (
          <EnvPopover
            code={code}
            env={env.data}
            projectId={env.data?.project_id ?? info?.project_id ?? null}
            onReload={async () => { await env.reload(); }}
            onClose={() => setOpen(null)}
            onMembers={() => setOpen("providers")}
          />
        )}
      </div>
    </div>
  );
}
