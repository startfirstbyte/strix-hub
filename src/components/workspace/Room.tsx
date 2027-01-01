import { createPortal } from "react-dom";
import { useCallback, useMemo, useRef, useState, type CSSProperties } from "react";
import { hub, type Attachment, type Member, type PermissionRequest, type QueuedRequest } from "../../lib/api";
import { HIDDEN_CRITICAL_POLL_MS, useHubQuery } from "../../stores/hubQueries";
import Chat, { type ChatEvent } from "./Chat";
import CanvasPanel from "./Canvas";
import Splitter, { useChatWidth } from "../shared/Splitter";
import { useProviderChanges } from "../inspector/useProviderChanges";
import { OpenFileContext } from "./markdown/inline";
import PreviewPanel from "./preview/PreviewPanel";
import { OpenPreviewContext, previewKey, type PreviewItem } from "./preview/previewItem";
import RoomInfoPanel from "../inspector/RoomInfoPanel";
import type { CanvasRef } from "../../lib/canvasRef";
import type { FileRef } from "../../lib/reply";
import { OpenCanvasContext, type CanvasOpener } from "./markdown/CanvasLink";
import RoomHeader from "./room/RoomHeader";
import type { HeaderPopover } from "./room/headerPopover";
import { usePermissionMode } from "./room/usePermissionMode";
import { useSidePanels } from "./room/useSidePanels";
import { useWorktreeOffer } from "./room/useWorktreeOffer";

const EMPTY_MEMBERS: Member[] = [];
const EMPTY_QUEUED: QueuedRequest[] = [];
const EMPTY_FILES: Attachment[] = [];
const EMPTY_PERMISSIONS: PermissionRequest[] = [];

export default function Room({ code, header, onOpenConnections, onOpenWorktree }: {
  code: string;
  header: HTMLDivElement | null;
  onOpenConnections: () => void;
  /** Opens New Room for this project folder with New worktree on. */
  onOpenWorktree?: (folder: string) => void;
}) {
  const [chatWidth, setChatWidth] = useChatWidth();
  const [headerPopover, setHeaderPopover] = useState<HeaderPopover | null>(null);
  const [preview, setPreview] = useState<{ item: PreviewItem; serial: number } | null>(null);
  const trigger = useRef<Element | null>(null);
  // Set only when the user opens content, so a panel that reappears on its own does not take focus.
  const focusPreview = useRef(false);
  const chatPane = useRef<HTMLElement>(null);
  const infoButton = useRef<HTMLButtonElement>(null);
  // A new object per click, so a second click on the same mention selects it again.
  const [revealBoard, setRevealBoard] = useState<CanvasRef | null>(null);
  const side = useSidePanels(code, chatPane, () => setRevealBoard(null));
  const { open: openPanel } = side;
  const openPreview = useCallback((item: PreviewItem) => {
    // A chip inside the panel is replaced with its content, so Close returns to what first opened the panel.
    const focused = document.activeElement;
    if (!focused?.closest(".pv-panel")) trigger.current = focused;
    focusPreview.current = true;
    setPreview((current) => ({ item, serial: (current?.serial ?? 0) + 1 }));
    openPanel("preview");
  }, [openPanel]);
  const focusOpenedPreview = useCallback((panel: HTMLElement | null) => {
    if (!panel || !focusPreview.current) return;
    focusPreview.current = false;
    panel.focus({ preventScroll: true });
  }, []);
  const openFile = useCallback((file: Attachment) => openPreview({ kind: "file", file }), [openPreview]);
  const openPath = useCallback((file: FileRef) => openPreview({ kind: "local", file }), [openPreview]);
  const activeKey = side.previewOpen && preview ? previewKey(preview.item) : null;
  const previewOpener = useMemo(() => ({ activeKey, open: openPreview }), [activeKey, openPreview]);
  const widePanelVisible = side.canvasVisible || side.previewVisible;

  function closePreview() {
    side.close("preview");
    const opener = trigger.current;
    // A virtualized chat row takes its button with it, and WebKit leaves the body focused when nothing was.
    if (opener instanceof window.HTMLElement && opener.isConnected && opener !== document.body) opener.focus();
    else chatPane.current?.querySelector<HTMLElement>("#msg")?.focus({ preventScroll: true });
  }

  const openCanvas = useCallback((ref: CanvasRef) => {
    setRevealBoard({ ...ref });
    openPanel("canvas");
  }, [openPanel]);

  const roomKey = ["room", code, "detail"];
  const room = useHubQuery(roomKey, () => hub.room(code), 3000);
  const env = useHubQuery(["room", code, "env"], () => hub.env(code), 8000);
  const files = useHubQuery(["room", code, "files"], () => hub.files(code), 5000);
  const permissions = useHubQuery(["room", code, "permissions"], () => hub.permissions(code), 2000, {
    hidden: HIDDEN_CRITICAL_POLL_MS,
  });

  const info = room.data?.room;
  // Where this room's files are, so a path in its worktree opens too.
  const folder = info?.work_folder ?? info?.folder ?? null;
  // Stable, so memoized chat messages are not rendered again.
  const canvasOpener = useMemo<CanvasOpener>(() => ({ folder, open: openCanvas }), [folder, openCanvas]);
  const worktreeOffer = useWorktreeOffer(info, room.data?.queued, onOpenWorktree);
  const lowMemory = room.data?.memory_pause;
  const agents = room.data?.members ?? EMPTY_MEMBERS;
  const activeAgents = agents.filter((m) => m.status !== "removed");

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
  const fullAccessEligibleIds = useMemo(
    () => new Set(room.data?.full_access_eligible_member_ids ?? []),
    [room.data?.full_access_eligible_member_ids],
  );
  const fullAccessWriters = useMemo(
    () => activeAgents.filter((member) => fullAccessEligibleIds.has(member.id)),
    [activeAgents, fullAccessEligibleIds],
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

  if (room.error && !info) {
    return <div className="empty"><p className="err">{room.error}</p></div>;
  }

  const outdatedMember = activeAgents.find((member) => member.id === room.data?.outdated_mode_member_id);
  const permissionModeProps = info ? {
    value: selectedMode,
    fullAccessSession: room.data?.full_access_session,
    fullAccessTurn: room.data?.full_access_turn,
    fullAccessWriters,
    saving: permissionMode.saving,
    working: activeAgents.some((member) => member.status === "working"),
    error: permissionMode.error,
    onSelect: (mode: "auto") => permissionMode.change(mode, Boolean(room.data?.full_access_session)),
    onGrantFullAccess: permissionMode.grantFullAccess,
    onRevokeFullAccess: permissionMode.revokeFullAccess,
    isSaving: permissionMode.isSaving,
    outdatedTurn: outdatedMember && {
      label: outdatedMember.label,
      mode: room.data?.outdated_mode ?? null,
      applying: permissionMode.applying,
      error: permissionMode.applyError,
      onApply: permissionMode.applyNow,
    },
  } : undefined;
  const chatLoadErrors = [
    ...(permissions.error ? [`Could not load permission requests: ${permissions.error}`] : []),
    ...(room.error ? [`Could not refresh the room: ${room.error}`] : []),
    ...(files.error ? [`Could not load files: ${files.error}`] : []),
  ];
  let chatPaneStyle: CSSProperties | undefined;
  if (side.canvasFull) chatPaneStyle = { display: "none" };
  else if (widePanelVisible) chatPaneStyle = { flexBasis: chatWidth };
  else if (side.chatCompact) chatPaneStyle = { flex: "1 1 0" };

  function closeInfo() {
    side.close("info");
    infoButton.current?.focus();
  }

  return (
    <>
      {header && createPortal(
        <RoomHeader info={info} activeAgents={activeAgents}
          env={env} waitingPermissionIds={waitingPermissionIds} providerChanges={providerChanges}
          open={headerPopover} setOpen={setHeaderPopover} onOpenConnections={onOpenConnections}
          infoButton={infoButton} infoOpen={side.infoOpen}
          onToggleInfo={() => (side.infoOpen ? side.close("info") : side.open("info"))}
          canvasOpen={side.canvasOpen}
          onToggleCanvas={() => (side.canvasOpen ? side.close("canvas") : side.open("canvas"))} />, header
      )}
      <section ref={chatPane} className={side.chatCompact ? "room split" : "room"} aria-label="Room"
        style={chatPaneStyle}>
        {lowMemory && (
          <div className="strip small" role="status" style={{ margin: "0 32px 8px" }}>
            Low memory ({lowMemory.free_percent}% free): Strix is not starting new turns. Running turns continue and messages are kept; agents wake again at {lowMemory.resume_percent}% free.
          </div>
        )}
        <OpenPreviewContext.Provider value={previewOpener}>
          <OpenCanvasContext.Provider value={canvasOpener}>
            <Chat key={code} code={code} members={agents} files={files.data ?? EMPTY_FILES}
              compact={side.chatCompact} hasFolder={info ? !!info.folder : undefined}
              permissionMode={permissionModeProps}
              loadErrors={chatLoadErrors}
              queued={room.data?.queued ?? EMPTY_QUEUED}
              onOpenWorktree={worktreeOffer}
              permissions={permissions.data ?? EMPTY_PERMISSIONS} onPermissionDecided={handlePermissionDecided}
              onChatEvent={handleChatEvent}
              onOpenFile={openFile} onOpenPath={openPath} />
          </OpenCanvasContext.Provider>
        </OpenPreviewContext.Provider>
      </section>
      {widePanelVisible && !side.canvasFull && <Splitter onResize={setChatWidth} />}
      {side.infoVisible && (
        <RoomInfoPanel code={code} env={env.data} error={env.error}
          projectId={env.data?.project_id ?? info?.project_id ?? null}
          onReload={async () => { await env.reload(); }}
          onClose={closeInfo} onMembers={() => setHeaderPopover("providers")} />
      )}
      {side.infoVisible && widePanelVisible && <Splitter label={side.previewVisible ? "Resize preview" : "Resize canvas"} onResize={setChatWidth} />}
      {side.previewVisible && preview && (
        <OpenCanvasContext.Provider value={canvasOpener}>
          <OpenFileContext.Provider value={openPath}>
            <PreviewPanel key={preview.serial} panelRef={focusOpenedPreview} item={preview.item} folder={folder} onClose={closePreview} />
          </OpenFileContext.Provider>
        </OpenCanvasContext.Provider>
      )}
      {side.canvasMounted && (
        <CanvasPanel code={code} version={env.data?.canvas_version ?? 0} full={side.canvasFull}
          hidden={!side.canvasVisible} besideInfo={side.infoOpen}
          members={activeAgents} reveal={revealBoard}
          onExpand={side.toggleCanvasFull} onClose={() => side.close("canvas")} />
      )}
    </>
  );
}
