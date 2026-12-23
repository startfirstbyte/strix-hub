import { useRef, useState, type DragEvent } from "react";

function hasFilesTransfer(e: DragEvent<HTMLElement>): boolean {
  return Array.from(e.dataTransfer?.types ?? []).includes("Files");
}

/** Accept files dragged onto an element. Spread `dragProps` on it and show an overlay while `dragging`. */
export function useFileDrop(onFiles: (files: File[]) => void) {
  const [dragging, setDragging] = useState(false);
  // Entering a child fires another enter before the leave of its parent, so count the depth.
  const dragDepth = useRef(0);

  const dragProps = {
    onDragEnter(e: DragEvent<HTMLElement>) {
      if (!hasFilesTransfer(e)) return;
      e.preventDefault();
      dragDepth.current += 1;
      setDragging(true);
    },
    onDragOver(e: DragEvent<HTMLElement>) {
      if (!hasFilesTransfer(e)) return;
      e.preventDefault();
      e.dataTransfer.dropEffect = "copy";
    },
    onDragLeave(e: DragEvent<HTMLElement>) {
      if (!hasFilesTransfer(e)) return;
      dragDepth.current = Math.max(0, dragDepth.current - 1);
      if (dragDepth.current === 0) setDragging(false);
    },
    onDrop(e: DragEvent<HTMLElement>) {
      if (!hasFilesTransfer(e)) return;
      e.preventDefault();
      dragDepth.current = 0;
      setDragging(false);
      const dropped = Array.from(e.dataTransfer.files ?? []);
      if (dropped.length) onFiles(dropped);
    },
  };

  return { dragging, dragProps };
}
