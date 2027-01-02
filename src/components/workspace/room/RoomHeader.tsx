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

function RoomCrumb({ info, branch }: { info: RoomHeaderProps["info"]; branch: string | null | undefined }) {
  const name = info?.name ?? "…";
  const isGeneral = Boolean(info?.general);
  const folderLabel = isGeneral ? "General" : (info?.project ?? "No folder");
  const folderTitle = isGeneral ? "General" : (info?.folder ?? info?.project ?? "No folder");
  return (
    <div className="room-crumb" data-tauri-drag-region="">
      <span className="crumb-folder" data-tauri-drag-region="" title={folderTitle}>
        {folderLabel}
      </span>
      <span className="crumb-sep" data-tauri-drag-region="" aria-hidden="true">/</span>
      <h1 className="crumb-title" data-tauri-drag-region="" title={name}>{name}</h1>
      {!isGeneral && info?.work_folder && (
        <WorktreeTag folder={info.work_folder} missing={info.work_folder_missing} branch={branch} />
      )}
    </div>
  );
}

function WorktreeTag({ folder, missing, branch }: { folder: string; missing?: boolean; branch: string | null | undefined }) {
  return (
    <span className={missing ? "crumb-worktree is-missing" : "crumb-worktree"}
      data-tauri-drag-region="" title={branch ? `${branch}\n${folder}` : folder}>
      {missing ? "Worktree not found" : "Worktree"}
    </span>
  );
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
  const isGeneral = Boolean(providers.info?.general);
  const dot = prDot(env.data);
  const branch = env.data?.git?.branch;
  const infoLabel = [
    `${infoOpen ? "Close" : "Open"} room info`,
    branch,
    dot === "var(--err)" && "a PR needs attention",
  ].filter(Boolean).join(", ");
  const canvasLabel = canvasOpen ? "Close canvas" : "Open canvas";

  return (
    <div className="room-head" data-tauri-drag-region="">
      <RoomCrumb info={providers.info} branch={branch} />
      <ProviderMenuButton {...providers} />
      {!isGeneral && (
        <div className="head-actions">
          <button ref={infoButton} className="btn icon-btn-sm" aria-pressed={infoOpen} aria-label={infoLabel} title={infoLabel}
            onClick={onToggleInfo}>
            {Icon.branch(16)}
            {dot && <span className="dot-sm" style={{ background: dot }} />}
          </button>
          <button className="btn icon-btn-sm" aria-pressed={canvasOpen} aria-label={canvasLabel} title={canvasLabel}
            onClick={onToggleCanvas}>
            {Icon.canvas(16)}
          </button>
        </div>
      )}
    </div>
  );
}
