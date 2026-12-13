import { createPortal } from "react-dom";
import { useMutation, useMutationState, useQueryClient } from "@tanstack/react-query";
import { useMemo, useState } from "react";
import { hub, type Attachment, type Env, type Handoff, type Member, type PermissionRequest, type RoomDetail, type RoomPermissionMode } from "../../lib/api";
import { Icon } from "../../lib/icons";
import { useHubQuery } from "../../stores/hubQueries";
import Chat, { type ChatEvent } from "./Chat";
import CanvasPanel from "./Canvas";
import Splitter, { useChatWidth } from "./Splitter";
import EnvPopover from "../inspector/EnvPopover";
import Members, { type MemberEvent } from "../inspector/Members";
import AddAgent from "../inspector/AddAgent";
import ProvidersDialog from "../inspector/ProvidersDialog";
import { useProviderChanges } from "../inspector/useProviderChanges";
import FileViewer from "../inspector/FileViewer";
import type { FileRef } from "../../lib/reply";

const EMPTY_MEMBERS: Member[] = [];
const EMPTY_HANDOFFS: Handoff[] = [];
const EMPTY_FILES: Attachment[] = [];
const EMPTY_PERMISSIONS: PermissionRequest[] = [];

/** Dots on the branch button: red when PR is CI, yellow when running. */
function prDot(env: Env | null): string | null {
  const open = env?.prs.filter((p) => p.state === "open" || p.state === "draft") ?? [];
  if (open.some((p) => p.checks === "fail" || p.conflict)) return "var(--err)";
  if (open.some((p) => p.checks === "pending")) return "var(--warn)";
  return null;
}

/** The current status of a provider in the labeling room. */
function ProviderState({ member, waitingPermission }: { member: Member; waitingPermission: boolean }) {
  if (waitingPermission) return <span className="member-state ask">Needs you</span>;
  if (member.status === "working") return <span className="member-state on">{Icon.spinner(14)}Working</span>;
  if (member.wake_error && member.status !== "working") {
    return <span className="member-state err" title={member.wake_error}>Wake failed</span>;
  }
  if (member.status === "offline") return <span className="member-state err">Offline</span>;
  return <span className="member-state">Idle</span>;
}

export default function Room({ code, header, onOpenRoles }: { code: string; header: HTMLDivElement | null; onOpenRoles: () => void }) {
  const [canvasOpen, setCanvasOpen] = useState(false);
  const [canvasFull, setCanvasFull] = useState(false);
  const [chatWidth, setChatWidth] = useChatWidth();
  const [envOpen, setEnvOpen] = useState(false);
  const [dialog, setDialog] = useState<null | "members" | "invite" | "providers">(null);
  const [file, setFile] = useState<Attachment | null>(null);
  const [localFile, setLocalFile] = useState<FileRef | null>(null);

  const client = useQueryClient();
  const roomKey = ["room", code, "detail"];
  const room = useHubQuery(roomKey, () => hub.room(code), 3000);
  const env = useHubQuery(["room", code, "env"], () => hub.env(code), 8000);
  const files = useHubQuery(["room", code, "files"], () => hub.files(code), 5000);
  const permissions = useHubQuery(["room", code, "permissions"], () => hub.permissions(code), 2000);

  const info = room.data?.room;
  const isLabels = info?.flow === "labels";
  const lowMemory = room.data?.memory_pause;
  const agents = room.data?.members ?? EMPTY_MEMBERS;
  const activeAgents = isLabels ? agents.filter((m) => m.status !== "removed") : agents;
  const hasMaster = agents.some((m) => m.master);
  const dot = prDot(env.data);
  const branch = env.data?.git?.branch;

  const providerChanges = useProviderChanges(code, room, () => {
    void env.reload();
    void permissions.reload();
  });

  const waitingPermissionIds = useMemo(
    () => new Set(permissions.data?.filter((p) => p.status === "pending").map((p) => p.member_id)),
    [permissions.data],
  );

  const permissionModeMutationKey = ["room", code, "permission-mode"];
  const permissionModeMutationFilter = { mutationKey: permissionModeMutationKey, exact: true };
  const permissionModeSave = useMutation({
    mutationKey: permissionModeMutationKey,
    mutationFn: (mode: RoomPermissionMode) => hub.setPermissionMode(code, mode),
    retry: false,
    onSuccess: async (saved) => {
      await client.cancelQueries({ queryKey: roomKey, exact: true });
      client.setQueryData<RoomDetail>(roomKey, (current) => current && ({
        ...current,
        room: { ...current.room, permission_mode: saved.permission_mode },
      }));
      void room.reloadInBackground();
    },
  });
  const latestPermissionModeSave = useMutationState({ filters: permissionModeMutationFilter }).at(-1);
  const permissionModeError = latestPermissionModeSave?.status === "error"
    ? String(latestPermissionModeSave.error)
    : null;
  const permissionModeSaving = latestPermissionModeSave?.status === "pending";
  const isPermissionModeSaving = () => client.isMutating(permissionModeMutationFilter) > 0;

  function changePermissionMode(mode: RoomPermissionMode) {
    if (!isPermissionModeSaving()) permissionModeSave.mutate(mode);
  }

  const selectedMode = info?.permission_mode ?? null;
  const modeLimits = room.data?.permission_mode_limits;
  const selectedModeError = selectedMode ? modeLimits?.[selectedMode]?.join(" ") || null : null;

  function handleChatEvent(event: ChatEvent) {
    if (event.kind !== "uploadDiscarded") void room.reload();
    if (event.kind === "uploadDiscarded" || (event.kind === "messageSent" && event.hasAttachments)) {
      void files.reload();
    }
  }

  function handlePermissionDecided() {
    void room.reload();
    void env.reload();
    return permissions.reload();
  }

  function handleMemberEvent(event: MemberEvent) {
    void room.reload();
    if (event !== "writerChanged") void env.reload();
    if (event === "memberRemoved" || event === "sessionRestarted") void permissions.reload();
  }

  const hasClaude = activeAgents.some((m) => m.app === "claude_code");
  const hasAgy = activeAgents.some((m) => m.app === "antigravity");
  const hasCodex = activeAgents.some((m) => m.app === "codex");
  const missingProviderLabel = !hasClaude && !hasAgy
    ? "Add provider"
    : !hasClaude
      ? "Add Claude"
      : !hasAgy
        ? "Add Antigravity"
        : !hasCodex ? "Add Codex" : null;

  if (room.error && !info) {
    return <div className="empty"><p className="err">{room.error}</p></div>;
  }

  return (
    <>
      {header && createPortal(
        <div className="room-head">
          <div className="grow">
            <div className="small muted cut">{info?.project ?? "No folder"}</div>
            {isLabels ? (
              <h1 className="cut">{info?.name ?? "…"}</h1>
            ) : (
              <div className="row" style={{ gap: 12, alignItems: "baseline", flexWrap: "wrap" }}>
                <h1>{info?.name ?? "…"}</h1>
                <button className="btn small" style={{ minHeight: 0, padding: "2px 6px" }} onClick={() => setDialog("members")}>
                  {agents.length} {agents.length === 1 ? "agent" : "agents"}
                </button>
                {(info?.pending_permissions ?? 0) > 0 && (
                  <span className="chip">{info?.pending_permissions} waiting for permission</span>
                )}
              </div>
            )}
          </div>
          <div className="row" style={{ gap: 2, position: "relative" }}>
            <button className="btn icon-btn" aria-haspopup="dialog" aria-expanded={envOpen}
              aria-label={`Environment and changes${branch ? `: ${branch}` : ""}`}
              title={branch ? `${branch}${dot === "var(--err)" ? ", a PR needs attention" : ""}` : "Environment and changes"}
              onClick={() => setEnvOpen(!envOpen)}>
              {Icon.branch()}
              {dot && <span className="dot" style={{ background: dot }} />}
            </button>
            <button className="btn icon-btn" aria-pressed={canvasOpen} aria-label={canvasOpen ? "Close canvas" : "Open canvas"}
              title={canvasOpen ? "Close canvas" : "Open canvas"} onClick={() => { setCanvasOpen(!canvasOpen); setCanvasFull(false); }}>
              {Icon.canvas()}
            </button>
            {isLabels ? (
              missingProviderLabel && (
                <button
                  type="button"
                  className={activeAgents.length === 0 ? "pri small" : "btn small"}
                  style={{ display: "inline-flex", alignItems: "center", gap: 6, minHeight: 36, padding: "6px 12px", whiteSpace: "nowrap", marginLeft: 4 }}
                  onClick={() => setDialog("providers")}
                >
                  {Icon.plus(15)}
                  {missingProviderLabel}
                </button>
              )
            ) : (
              <button className="pri icon-btn" style={{ padding: 0, display: "inline-flex", alignItems: "center", justifyContent: "center" }}
                aria-label="Add agent" title="Add agent" onClick={() => setDialog("invite")}>
                {Icon.addAgent()}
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
                onMembers={() => { setEnvOpen(false); setDialog(isLabels ? "providers" : "members"); }}
                onRoles={() => { setEnvOpen(false); onOpenRoles(); }}
              />
            )}
          </div>
        </div>, header
      )}
      <section className={canvasOpen ? "room split" : "room"} aria-label="Room"
        style={canvasOpen ? (canvasFull ? { display: "none" } : { flexBasis: chatWidth }) : undefined}>
        {isLabels && !canvasOpen && (
          <div className="members-strip" aria-label="Providers in this room">
            {activeAgents.map((m) => (
              <button
                key={m.id}
                type="button"
                className="member-pill"
                style={{ cursor: "pointer" }}
                onClick={() => setDialog("providers")}
              >
                <span className={`pdot ${m.app === "codex" ? "c-codex" : m.app === "claude_code" ? "c-claude" : "c-agy"}`} />
                <b>{m.label}</b>
                {m.master && (
                  <span role="img" title="Master" aria-label="Master" style={{ color: "var(--accent)", display: "inline-flex" }}>
                    {Icon.star(14, true)}
                  </span>
                )}
                <span className="muted">{m.labels?.length ? m.labels.map((l) => l.name).join(" · ") : "No labels"}</span>
                <span className="member-sep" />
                <ProviderState member={m} waitingPermission={waitingPermissionIds.has(m.id)} />
              </button>
            ))}
            <button type="button" className="btn small" style={{ minHeight: 32, padding: "2px 10px" }} onClick={() => setDialog("providers")}>
              {Icon.edit(14)}Edit labels
            </button>
          </div>
        )}
        {isLabels && canvasOpen && activeAgents.length > 0 && (
          <div className="members-grid" aria-label="Providers in this room">
            {activeAgents.map((m) => (
              <button
                key={m.id}
                type="button"
                className="member-card"
                style={{ border: 0, textAlign: "left", cursor: "pointer" }}
                onClick={() => setDialog("providers")}
              >
                <span className="member-card-top">
                  <span className={`pdot ${m.app === "codex" ? "c-codex" : m.app === "claude_code" ? "c-claude" : "c-agy"}`} />
                  <b className="cut">{m.label}</b>
                  {m.master && (
                    <span role="img" title="Master" aria-label="Master" style={{ color: "var(--accent)", display: "inline-flex" }}>
                      {Icon.star(13, true)}
                    </span>
                  )}
                  <ProviderState member={m} waitingPermission={waitingPermissionIds.has(m.id)} />
                </span>
                <span className="member-card-labs" style={{ display: "block" }}>
                  {m.labels?.length ? m.labels.map((l) => l.name).join(" · ") : "No labels"}
                </span>
              </button>
            ))}
          </div>
        )}
        {lowMemory && (
          <div className="strip small" role="status" style={{ margin: "0 32px 8px" }}>
            Low memory ({lowMemory.free_percent}% free): Strix is not starting new turns. Running turns continue and messages are kept; agents wake again at {lowMemory.resume_percent}% free.
          </div>
        )}
        <Chat code={code} members={agents} handoffs={room.data?.handoffs ?? EMPTY_HANDOFFS} files={files.data ?? EMPTY_FILES}
          compact={canvasOpen} hasFolder={info ? !!info.folder : undefined} isLabels={isLabels}
          permissionMode={info ? {
            value: selectedMode, limits: modeLimits, saving: permissionModeSaving,
            notices: room.data?.permission_mode_notices,
            working: activeAgents.some((member) => member.status === "working"),
            error: permissionModeError ?? selectedModeError, onSelect: changePermissionMode,
            isSaving: isPermissionModeSaving,
          } : undefined}
          permissions={permissions.data ?? EMPTY_PERMISSIONS} onPermissionDecided={handlePermissionDecided}
          onChatEvent={handleChatEvent}
          onOpenFile={setFile} onOpenPath={setLocalFile} onOpenCanvas={() => setCanvasOpen(true)} />
      </section>
      {canvasOpen && !canvasFull && <Splitter onResize={setChatWidth} />}
      {canvasOpen && (
        <CanvasPanel code={code} version={env.data?.canvas_version ?? 0} full={canvasFull}
          isLabels={isLabels} members={activeAgents} folder={info?.folder ?? null}
          onExpand={() => setCanvasFull(!canvasFull)} onClose={() => { setCanvasOpen(false); setCanvasFull(false); }} />
      )}
      {!isLabels && dialog === "members" && (
        <Members code={code} members={agents} env={env.data} waitingPermissionIds={waitingPermissionIds}
          onClose={() => setDialog(null)} onMemberEvent={handleMemberEvent} />
      )}
      {!isLabels && dialog === "invite" && info && <AddAgent room={info} hasMaster={hasMaster} onClose={() => setDialog(null)} onAdded={() => void room.reload()} />}
      {isLabels && dialog === "providers" && info && (
        <ProvidersDialog
          room={info}
          members={activeAgents}
          waitingPermissionIds={waitingPermissionIds}
          onClose={() => setDialog(null)}
          changes={providerChanges}
        />
      )}
      {file && <FileViewer file={file} onClose={() => setFile(null)} />}
      {localFile && <FileViewer local={localFile} onClose={() => setLocalFile(null)} />}
    </>
  );
}
