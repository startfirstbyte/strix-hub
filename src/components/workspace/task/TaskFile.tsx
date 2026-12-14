import type { KeyboardEvent } from "react";
import type { Attachment } from "../../../lib/api";
import { Icon } from "../../../lib/icons";

export function isCanvasPath(path: string): boolean {
  const p = path.replace(/\\/g, "/");
  return p.startsWith(".strix/canvas/") || p.startsWith("/.strix/canvas/");
}

/** Stop Space/Enter on a button inside `<summary>` from also toggling the parent `<details>`. */
export function stopSummaryKey(e: KeyboardEvent<HTMLButtonElement>) {
  if (e.key === " " || e.key === "Enter") {
    e.stopPropagation();
  }
}

export default function TaskFile({ file, summary, onOpenCanvas, onOpenFile }: {
  file: Attachment;
  summary?: boolean;
  onOpenCanvas?: () => void;
  onOpenFile: (file: Attachment) => void;
}) {
  const canvas = isCanvasPath(file.path);
  const icon = canvas ? Icon.canvas : file.mime.startsWith("image/") ? Icon.image : Icon.file;
  return (
    <button
      type="button"
      className="task-file"
      title={canvas && onOpenCanvas ? `${file.path}\nOpen Canvas` : file.path}
      onClick={(event) => {
        if (summary) {
          event.preventDefault();
          event.stopPropagation();
        }
        if (canvas && onOpenCanvas) onOpenCanvas();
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
