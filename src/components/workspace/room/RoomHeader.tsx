import type { RefObject } from "react";
import type { Env } from "../../../lib/api";
import { Icon } from "../../../lib/icons";
import ProviderMenuButton, { type ProviderMenuButtonProps } from "./ProviderMenuButton";

/** Dots on the branch button: red when PR is CI, yellow when running. */
function prDot(env: Env | null): string | null {
  const open = env?.prs.filter((p) => p.state === "open" || p.state === "draft") ?? [];
  if (open.some((p) => p.checks === "fail" || p.conflict)) return "var(--err)";
  if (open.some((p) => p.checks === "pending")) return "var(--warn)";
  return null;
}

type RoomHeaderProps = ProviderMenuButtonProps & {
  env: { data: Env | null };
  infoButton: RefObject<HTMLButtonElement | null>;
  infoOpen: boolean;
  onToggleInfo: () => void;
  canvasOpen: boolean;
  onToggleCanvas: () => void;
};

/** Room controls, portaled by Room into the shared window header. */
export default function RoomHeader(props: RoomHeaderProps) {
  const { env, infoButton, infoOpen, onToggleInfo, canvasOpen, onToggleCanvas, ...providers } = props;
  const { info } = providers;
  const dot = prDot(env.data);
  const branch = env.data?.git?.branch;
  const infoLabel = [
    `${infoOpen ? "Close" : "Open"} room info`,
    branch,
    dot === "var(--err)" && "a PR needs attention",
  ].filter(Boolean).join(", ");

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
        <button ref={infoButton} className="btn icon-btn-sm" aria-pressed={infoOpen} aria-label={infoLabel} title={infoLabel}
          onClick={onToggleInfo}>
          {Icon.branch(16)}
          {dot && <span className="dot-sm" style={{ background: dot }} />}
        </button>
        <button className="btn icon-btn-sm" aria-pressed={canvasOpen} aria-label={canvasOpen ? "Close canvas" : "Open canvas"}
          title={canvasOpen ? "Close canvas" : "Open canvas"} onClick={onToggleCanvas}>
          {Icon.canvas(16)}
        </button>
      </div>
    </div>
  );
}
