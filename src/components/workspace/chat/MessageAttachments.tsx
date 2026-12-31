import { focusTrigger, usePreviewPressed } from "../preview/previewItem";
import type { Attachment, Message } from "../../../lib/api";
import { Icon } from "../../../lib/icons";
import { useCanvasLink } from "../markdown/CanvasLink";
import { formatBytes } from "./useAttachments";

/** Merge message attachments and room files, deduplicating by ID. */
export function attachmentsOf(m: Message, roomFiles: Attachment[]): Attachment[] {
  const map = new Map<number, Attachment>();
  for (const f of m.attachments ?? []) map.set(f.id, f);
  for (const f of roomFiles) {
    if (f.message_id === m.id && !map.has(f.id)) map.set(f.id, f);
  }
  return [...map.values()].sort((a, b) => a.id - b.id);
}

/** Pictures are shown by MessageImages; a linked file and every other type get a card. */
export function splitAttachments(items: Attachment[]): { images: Attachment[]; files: Attachment[] } {
  const isImage = (f: Attachment) => !f.linked && f.mime.startsWith("image/");
  return { images: items.filter(isImage), files: items.filter((f) => !isImage(f)) };
}

/** An attached file that is not shown as an image. An artboard opens in Canvas instead of the file viewer. */
function AttachmentCard({ file, onOpen }: { file: Attachment; onOpen: (f: Attachment) => void }) {
  const pressed = usePreviewPressed();
  const openCanvas = useCanvasLink(file.path);
  return (
    <button type="button" aria-pressed={openCanvas ? undefined : pressed({ kind: "file", file })} className={file.linked ? "card-file linked-file" : "card-file"}
      title={openCanvas ? "Open in Canvas" : undefined}
      onClick={openCanvas ?? ((event) => {
        focusTrigger(event);
        onOpen(file);
      })}>
      <span style={{ color: "var(--ink-2)" }}>{openCanvas ? Icon.canvas(18) : Icon.file(18)}</span>
      <span className="grow">
        <span style={{ display: "block", fontWeight: 500 }}>{file.name}</span>
        <span className="small muted">{file.linked ? "Project file · linked" : formatBytes(file.bytes)} · {file.path}</span>
      </span>
    </button>
  );
}

export default function MessageAttachments({ items, onOpen }: { items: Attachment[]; onOpen: (f: Attachment) => void }) {
  if (!items.length) return null;
  return (
    <div className="msg-attachments">
      {items.map((f) => <AttachmentCard key={f.id} file={f} onOpen={onOpen} />)}
    </div>
  );
}
