import { createPortal } from "react-dom";
import { useCallback, useMemo, useRef, useState } from "react";
import CanvasPanel from "./Canvas";
import Splitter, { useChatWidth } from "../shared/Splitter";
import { useProviderChanges } from "../inspector/useProviderChanges";
import RoomInfoPanel from "../inspector/RoomInfoPanel";
import type { CanvasRef } from "../../lib/canvasRef";
import type { CanvasOpener } from "./markdown/CanvasLink";
import ChatPane from "./room/ChatPane";
import RoomChat from "./room/RoomChat";
import RoomHeader from "./room/RoomHeader";
import RoomPreview from "./room/RoomPreview";
import type { HeaderPopover } from "./room/headerPopover";
import { useRoomData } from "./room/useRoomData";
import { useRoomPermissionMode } from "./room/useRoomPermissionMode";
import { useRoomPreview } from "./room/useRoomPreview";
import { useSidePanels } from "./room/useSidePanels";
import { useWorktreeOffer } from "./room/useWorktreeOffer";

export default function Room({ code, header, onOpenConnections, onOpenWorktree }: {
  code: string;
  header: HTMLDivElement | null;
  onOpenConnections: () => void;
  /** Opens New Room for this project folder with New worktree on. */
  onOpenWorktree?: (folder: string) => void;
}) {
  const [chatWidth, setChatWidth] = useChatWidth();
  const [headerPopover, setHeaderPopover] = useState<HeaderPopover | null>(null);
  const chatPane = useRef<HTMLElement>(null);
  const infoButton = useRef<HTMLButtonElement>(null);
  // A new object per click, so a second click on the same mention selects it again.
  const [revealBoard, setRevealBoard] = useState<CanvasRef | null>(null);
  const data = useRoomData(code);
  const { room, env, permissions, info, folder, activeAgents } = data;
  const isGeneral = Boolean(info?.general);
  const side = useSidePanels(code, chatPane, () => setRevealBoard(null), isGeneral);
  const { open: openPanel } = side;
  const preview = useRoomPreview(side, chatPane);
  const widePanelVisible = side.canvasVisible || side.previewVisible;

  const openCanvas = useCallback((ref: CanvasRef) => {
    setRevealBoard({ ...ref });
    openPanel("canvas");
  }, [openPanel]);

  // Stable, so memoized chat messages are not rendered again. General rooms keep Canvas off.
  const canvasOpener = useMemo<CanvasOpener | null>(
    () => (isGeneral ? null : { folder, open: openCanvas }),
    [isGeneral, folder, openCanvas],
  );
  const worktreeOffer = useWorktreeOffer(info, data.queued, onOpenWorktree);

  const providerChanges = useProviderChanges(code, room, () => {
    void env.reload();
    void permissions.reload();
  });

  const waitingPermissionIds = useMemo(
    () => new Set(permissions.data?.filter((p) => p.status === "pending").map((p) => p.member_id)),
    [permissions.data],
  );

  const permissionMode = useRoomPermissionMode(code, data);

  if (room.error && !info) {
    return <div className="empty"><p className="err">{room.error}</p></div>;
  }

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
      <ChatPane paneRef={chatPane} compact={side.chatCompact} hidden={side.canvasFull}
        widePanel={widePanelVisible} width={chatWidth} memoryPause={data.memoryPause}>
        <RoomChat code={code} data={data} compact={side.chatCompact} permissionMode={permissionMode}
          onOpenWorktree={worktreeOffer} preview={preview} canvasOpener={canvasOpener} />
      </ChatPane>
      {widePanelVisible && !side.canvasFull && <Splitter onResize={setChatWidth} />}
      {side.infoVisible && (
        <RoomInfoPanel code={code} env={env.data} error={env.error}
          projectId={data.projectId}
          onReload={async () => { await env.reload(); }}
          onClose={closeInfo} onMembers={() => setHeaderPopover("providers")} />
      )}
      {side.infoVisible && widePanelVisible && <Splitter label={side.previewVisible ? "Resize preview" : "Resize canvas"} onResize={setChatWidth} />}
      {side.previewVisible && preview.shown && (
        <RoomPreview item={preview.shown.item} serial={preview.shown.serial} folder={folder} panelRef={preview.panelRef}
          onClose={preview.close} onOpenPath={preview.openPath} canvasOpener={canvasOpener} />
      )}
      {side.canvasMounted && (
        <CanvasPanel code={code} version={data.canvasVersion} full={side.canvasFull}
          hidden={!side.canvasVisible} besideInfo={side.infoOpen}
          members={activeAgents} reveal={revealBoard}
          onExpand={side.toggleCanvasFull} onClose={() => side.close("canvas")} />
      )}
    </>
  );
}
