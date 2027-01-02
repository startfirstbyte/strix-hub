import type { Attachment, PermissionRequest, QueuedRequest } from "../../../lib/api";
import Chat, { type ChatProps } from "../Chat";
import { OpenCanvasContext, type CanvasOpener } from "../markdown/CanvasLink";
import { OpenPreviewContext } from "../preview/previewItem";
import type { useRoomData } from "./useRoomData";
import type { useRoomPreview } from "./useRoomPreview";

const EMPTY_QUEUED: QueuedRequest[] = [];
const EMPTY_FILES: Attachment[] = [];
const EMPTY_PERMISSIONS: PermissionRequest[] = [];

/** The chat of one room, wired to what the room reads and to the panels beside it. */
export default function RoomChat({ code, data, compact, permissionMode, onOpenWorktree, preview, canvasOpener }: {
  code: string;
  data: ReturnType<typeof useRoomData>;
  compact: boolean;
  permissionMode: ChatProps["permissionMode"];
  onOpenWorktree: ChatProps["onOpenWorktree"];
  preview: ReturnType<typeof useRoomPreview>;
  canvasOpener: CanvasOpener | null;
}) {
  const { info } = data;
  return (
    <OpenPreviewContext.Provider value={preview.opener}>
      <OpenCanvasContext.Provider value={canvasOpener}>
        <Chat key={code} code={code} members={data.agents} files={data.files.data ?? EMPTY_FILES}
          compact={compact} hasFolder={info ? !!info.folder : undefined} general={Boolean(info?.general)}
          permissionMode={permissionMode}
          loadErrors={data.loadErrors}
          queued={data.queued ?? EMPTY_QUEUED}
          onOpenWorktree={onOpenWorktree}
          permissions={data.permissions.data ?? EMPTY_PERMISSIONS} onPermissionDecided={data.handlePermissionDecided}
          onChatEvent={data.handleChatEvent}
          onOpenFile={preview.openFile} onOpenPath={preview.openPath} />
      </OpenCanvasContext.Provider>
    </OpenPreviewContext.Provider>
  );
}
