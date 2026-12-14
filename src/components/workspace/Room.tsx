import { createPortal } from "react-dom";
import { useLayoutEffect, useMemo, useRef, useState } from "react";
import { hub, type Attachment, type Handoff, type Member, type PermissionRequest } from "../../lib/api";
import { useHubQuery } from "../../stores/hubQueries";
import Chat, { type ChatEvent } from "./Chat";
import CanvasPanel from "./Canvas";
import Splitter, { useChatWidth } from "../shared/Splitter";
import Members, { type MemberEvent } from "../inspector/Members";
import AddAgent from "../inspector/AddAgent";
import { useProviderChanges } from "../inspector/useProviderChanges";
import FileViewer from "../inspector/FileViewer";
import type { FileRef } from "../../lib/reply";
import RoomHeader, { type HeaderPopover } from "./room/RoomHeader";
import { usePermissionMode } from "./room/usePermissionMode";

const EMPTY_MEMBERS: Member[] = [];
const EMPTY_HANDOFFS: Handoff[] = [];
const EMPTY_FILES: Attachment[] = [];
const EMPTY_PERMISSIONS: PermissionRequest[] = [];

export default function Room({ code, header, onOpenRoles }: { code: string; header: HTMLDivElement | null; onOpenRoles: () => void }) {
  const [canvasState, setCanvasState] = useState<"closed" | "open" | "closing">("closed");
  const canvasOpen = canvasState === "open";
  const canvasMounted = canvasState !== "closed";
  const slideOffset = useRef<number | null>(null);
  const wasFull = useRef(false);
  const [canvasFull, setCanvasFull] = useState(false);
  const [chatWidth, setChatWidth] = useChatWidth();
  const [envOpen, setEnvOpen] = useState(false);
  const [headerPopover, setHeaderPopover] = useState<HeaderPopover>(null);
  const [dialog, setDialog] = useState<null | "members" | "invite">(null);
  const [file, setFile] = useState<Attachment | null>(null);
  const [localFile, setLocalFile] = useState<FileRef | null>(null);
  const chatPane = useRef<HTMLElement>(null);

  useLayoutEffect(() => {
    const first = chatPane.current?.nextElementSibling;
    const canvas = canvasFull ? first : first?.nextElementSibling;
    const finishClose = () => {
      setCanvasState("closed");
      setCanvasFull(false);
    };
    const previous = slideOffset.current;
    slideOffset.current = null;
    const resized = wasFull.current !== canvasFull;
    wasFull.current = canvasFull;
    if (canvasState === "closed" || resized) return;
    if (!first || !canvas?.animate || window.matchMedia("(prefers-reduced-motion: reduce)").matches) {
      if (!canvasOpen) finishClose();
      return;
    }

    // Keep pane widths fixed and resume interrupted slides from the visible position.
    const distance = canvas.getBoundingClientRect().right - first.getBoundingClientRect().left;
    const from = previous ?? (canvasOpen ? distance : 0);
    const to = canvasOpen ? 0 : distance;
    const frames = [from, to].map(x => ({ transform: x ? `translateX(${x}px)` : "translateX(0)" }));
    const timing: KeyframeAnimationOptions = { duration: 220, easing: "cubic-bezier(.2, .8, .2, 1)", fill: canvasOpen ? "none" : "forwards" };
    const slides = (canvasFull ? [canvas] : [first, canvas]).map(el => el.animate(frames, timing));
    if (!canvasOpen) slides[0].onfinish = finishClose;
    return () => {
      const progress = slides[0].effect?.getComputedTiming().progress;
      if (progress != null && progress < 1 && first.isConnected) {
        slideOffset.current = from + (to - from) * progress;
      }
      slides[0].onfinish = null;
      slides.forEach(slide => slide.cancel());
    };
  }, [canvasState, canvasFull, canvasOpen]);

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

  const providerChanges = useProviderChanges(code, room, () => {
    void env.reload();
    void permissions.reload();
  });

  const waitingPermissionIds = useMemo(
    () => new Set(permissions.data?.filter((p) => p.status === "pending").map((p) => p.member_id)),
    [permissions.data],
  );

  const permissionMode = usePermissionMode(code, roomKey, room.reloadInBackground);

  const selectedMode = info?.permission_mode ?? null;
  const modeLimits = room.data?.permission_mode_limits;
  const selectedModeError = selectedMode ? modeLimits?.[selectedMode]?.join(" ") || null : null;
  const fullAccessEligibleIds = useMemo(
    () => new Set(room.data?.full_access_eligible_member_ids ?? []),
    [room.data?.full_access_eligible_member_ids],
  );
  const fullAccessWriters = useMemo(
    () => activeAgents.filter((member) => fullAccessEligibleIds.has(member.id)),
    [activeAgents, fullAccessEligibleIds],
  );
  const fullAccessMember = useMemo(
    () => activeAgents.find((member) => member.id === room.data?.full_access_member_id) ?? null,
    [activeAgents, room.data?.full_access_member_id],
  );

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

  if (room.error && !info) {
    return <div className="empty"><p className="err">{room.error}</p></div>;
  }

  return (
    <>
      {header && createPortal(
        <RoomHeader code={code} info={info} isLabels={isLabels} agents={agents} activeAgents={activeAgents}
          env={env} waitingPermissionIds={waitingPermissionIds} providerChanges={providerChanges}
          popover={headerPopover} setPopover={setHeaderPopover} envOpen={envOpen} setEnvOpen={setEnvOpen}
          canvasOpen={canvasOpen} onToggleCanvas={() => { setCanvasState(canvasOpen ? "closing" : "open"); }}
          onOpenDialog={setDialog} onOpenRoles={onOpenRoles} />, header
      )}
      <section ref={chatPane} className={canvasMounted ? "room split" : "room"} aria-label="Room"
        style={canvasMounted ? (canvasFull ? { display: "none" } : { flexBasis: chatWidth }) : undefined}>
        {lowMemory && (
          <div className="strip small" role="status" style={{ margin: "0 32px 8px" }}>
            Low memory ({lowMemory.free_percent}% free): Strix is not starting new turns. Running turns continue and messages are kept; agents wake again at {lowMemory.resume_percent}% free.
          </div>
        )}
        <Chat key={code} code={code} members={agents} handoffs={room.data?.handoffs ?? EMPTY_HANDOFFS} files={files.data ?? EMPTY_FILES}
          compact={canvasMounted} hasFolder={info ? !!info.folder : undefined} isLabels={isLabels}
          permissionMode={info ? {
            value: selectedMode,
            baseMode: room.data?.base_permission_mode,
            fullAccessSession: room.data?.full_access_session,
            fullAccessMember,
            fullAccessWriters,
            limits: modeLimits,
            saving: permissionMode.saving,
            notices: room.data?.permission_mode_notices,
            working: activeAgents.some((member) => member.status === "working"),
            error: permissionMode.error ?? selectedModeError,
            onSelect: permissionMode.change,
            onGrantFullAccess: permissionMode.grantFullAccess,
            onRevokeFullAccess: permissionMode.revokeFullAccess,
            isSaving: permissionMode.isSaving,
          } : undefined}
          loadErrors={[
            ...(permissions.error ? [`Could not load permission requests: ${permissions.error}`] : []),
            ...(room.error ? [`Could not refresh the room: ${room.error}`] : []),
            ...(files.error ? [`Could not load files: ${files.error}`] : []),
          ]}
          permissions={permissions.data ?? EMPTY_PERMISSIONS} onPermissionDecided={handlePermissionDecided}
          onChatEvent={handleChatEvent}
          onOpenFile={setFile} onOpenPath={setLocalFile} onOpenCanvas={() => setCanvasState("open")} />
      </section>
      {canvasMounted && !canvasFull && <Splitter onResize={setChatWidth} />}
      {canvasMounted && (
        <CanvasPanel code={code} version={env.data?.canvas_version ?? 0} full={canvasFull}
          isLabels={isLabels} members={activeAgents} folder={info?.folder ?? null}
          onExpand={() => { if (canvasOpen) setCanvasFull(!canvasFull); }} onClose={() => { setCanvasState("closing"); }} />
      )}
      {!isLabels && dialog === "members" && (
        <Members code={code} members={agents} env={env.data} waitingPermissionIds={waitingPermissionIds}
          onClose={() => setDialog(null)} onMemberEvent={handleMemberEvent} />
      )}
      {!isLabels && dialog === "invite" && info && <AddAgent room={info} hasMaster={hasMaster} onClose={() => setDialog(null)} onAdded={() => void room.reload()} />}
      {file && <FileViewer file={file} onClose={() => setFile(null)} />}
      {localFile && <FileViewer local={localFile} onClose={() => setLocalFile(null)} />}
    </>
  );
}
