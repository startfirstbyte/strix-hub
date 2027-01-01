import type { KeyboardEvent } from "react";
import { focusTrigger, usePreviewPressed } from "../preview/previewItem";
import type { Attachment } from "../../../lib/api";
import { Icon } from "../../../lib/icons";
import { useCanvasLink } from "../markdown/CanvasLink";

/** Stop Space/Enter on a button inside `<summary>` from also toggling the parent `<details>`. */
export function stopSummaryKey(e: KeyboardEvent<HTMLButtonElement>) {
  if (e.key === " " || e.key === "Enter") {
    e.stopPropagation();
  }
}

function fileIcon(opensCanvas: boolean, mime: string) {
  if (opensCanvas) return Icon.canvas;
  return mime.startsWith("image/") ? Icon.image : Icon.file;
}

export default function TaskFile({ file, summary, onOpenFile }: {
  file: Attachment;
  summary?: boolean;
  onOpenFile: (file: Attachment) => void;
}) {
  const pressed = usePreviewPressed();
  const openCanvas = useCanvasLink(file.path);
  const icon = fileIcon(Boolean(openCanvas), file.mime);
  return (
    <button
      type="button"
      aria-pressed={openCanvas ? undefined : pressed({ kind: "file", file })} className="task-file"
      title={openCanvas ? `${file.path}\nOpen in Canvas` : file.path}
      onClick={(event) => {
        if (summary) {
          event.preventDefault();
          event.stopPropagation();
        }
        if (openCanvas) {
          openCanvas();
          return;
        }
        focusTrigger(event);
        onOpenFile(file);
      }}
      onKeyDown={summary ? stopSummaryKey : undefined}
      onKeyUp={summary ? stopSummaryKey : undefined}
    >
      {icon(summary ? 14 : 13)}
      <span className="cut">{file.name}</span>
    </button>
  );
}
