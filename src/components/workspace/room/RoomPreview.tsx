import type { FileRef } from "../../../lib/reply";
import { OpenCanvasContext, type CanvasOpener } from "../markdown/CanvasLink";
import { OpenFileContext } from "../markdown/inline";
import PreviewPanel from "../preview/PreviewPanel";
import type { PreviewItem } from "../preview/previewItem";

/** The preview panel, where artboard chips and file chips work as in the chat. */
export default function RoomPreview({ item, serial, folder, panelRef, onClose, onOpenPath, canvasOpener }: {
  item: PreviewItem;
  /** Rises with each opening, which remounts the panel. */
  serial: number;
  folder: string | null;
  panelRef: (panel: HTMLElement | null) => void;
  onClose: () => void;
  onOpenPath: (file: FileRef) => void;
  canvasOpener: CanvasOpener | null;
}) {
  return (
    <OpenCanvasContext.Provider value={canvasOpener}>
      <OpenFileContext.Provider value={onOpenPath}>
        <PreviewPanel key={serial} panelRef={panelRef} item={item} folder={folder} onClose={onClose} />
      </OpenFileContext.Provider>
    </OpenCanvasContext.Provider>
  );
}
