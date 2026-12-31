import { createContext, useContext } from "react";
import type { Tokens } from "marked";
import type { GraphImage } from "../../../lib/mermaid";
import type { Attachment } from "../../../lib/api";
import type { FileRef } from "../../../lib/reply";

export type PreviewItem =
  | { kind: "graph"; code: string; image: GraphImage }
  | { kind: "table"; table: Tokens.Table }
  | { kind: "file"; file: Attachment }
  | { kind: "local"; file: FileRef };

export function previewKey(item: PreviewItem): string {
  switch (item.kind) {
    case "graph": return `g${item.code}`;
    case "table": return `t${item.table.raw}`;
    case "file": return `a${item.file.id}`;
    case "local": return `l${item.file.path}:${item.file.lines ?? ""}`;
  }
}

export const OpenPreviewContext = createContext<{
  activeKey: string | null;
  open: (item: PreviewItem) => void;
} | null>(null);

/** WebKit may skip focus on click, and closing the preview or dialog returns focus to the clicked control. */
export function focusTrigger(event: { currentTarget: HTMLElement }) {
  event.currentTarget.focus();
}

export function usePreviewPressed() {
  const preview = useContext(OpenPreviewContext);
  return (item: PreviewItem) => preview ? preview.activeKey === previewKey(item) : undefined;
}
