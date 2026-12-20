import type { KeyboardEvent } from "react";
import type { Attachment } from "../../../lib/api";
import { Icon } from "../../../lib/icons";
import { useCanvasLink } from "../markdown/CanvasLink";

/** Stop Space/Enter on a button inside `<summary>` from also toggling the parent `<details>`. */
export function stopSummaryKey(e: KeyboardEvent<HTMLButtonElement>) {
  if (e.key === " " || e.key === "Enter") {
    e.stopPropagation();
  }
}

export default function TaskFile({ file, summary, onOpenFile }: {
  file: Attachment;
  summary?: boolean;
  onOpenFile: (file: Attachment) => void;
}) {
  const openCanvas = useCanvasLink(file.path);
  const icon = openCanvas ? Icon.canvas : file.mime.startsWith("image/") ? Icon.image : Icon.file;
  return (
    <button
      type="button"
      className="task-file"
      title={openCanvas ? `${file.path}\nOpen in Canvas` : file.path}
      onClick={(event) => {
        if (summary) {
          event.preventDefault();
          event.stopPropagation();
        }
        if (openCanvas) openCanvas();
        else onOpenFile(file);
      }}
      onKeyDown={summary ? stopSummaryKey : undefined}
      onKeyUp={summary ? stopSummaryKey : undefined}
    >
      {icon(summary ? 14 : 13)}
      <span className="cut">{file.name}</span>
    </button>
  );
}
