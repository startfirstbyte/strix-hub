import { createContext, Fragment, useContext, type ReactNode } from "react";
import { canvasRefFromPath, splitCanvasRefs, type CanvasRef } from "../../../lib/canvasRef";
import { Icon } from "../../../lib/icons";

export interface CanvasOpener {
  /** The room's project folder: an absolute path names an artboard only inside it. */
  folder: string | null;
  open: (ref: CanvasRef) => void;
}

/** Set by the room: chat text that names an artboard opens it in the Canvas panel. */
export const OpenCanvasContext = createContext<CanvasOpener | null>(null);

/** The artboard `path` names and the action that shows it, or null outside a room or for any other path. */
export function useCanvasTarget(path: string): { ref: CanvasRef; open: () => void } | null {
  const opener = useContext(OpenCanvasContext);
  const ref = opener ? canvasRefFromPath(path, opener.folder) : null;
  if (!opener || !ref) return null;
  return { ref, open: () => opener.open(ref) };
}

/** The click action for `path`, or null when it is not an artboard or no Canvas is available. */
export function useCanvasLink(path: string): (() => void) | null {
  return useCanvasTarget(path)?.open ?? null;
}

export function CanvasChip({ canvasRef, path, onOpen }: { canvasRef: CanvasRef; path: string; onOpen: () => void }) {
  return (
    <button type="button" className="file-chip" title={`${path}\nOpen in Canvas`} onClick={onOpen}>
      {Icon.canvas(13)}
      <span className="fc-name">{canvasRef.page}/{canvasRef.file}</span>
    </button>
  );
}

/** A chip for `path` when it names an artboard, otherwise `fallback`. */
export function CanvasPath({ path, fallback }: { path: string; fallback: ReactNode }) {
  const target = useCanvasTarget(path);
  return target ? <CanvasChip canvasRef={target.ref} path={path} onOpen={target.open} /> : fallback;
}

/** Plain text, with the artboard paths it mentions as chips. */
export function CanvasText({ text }: { text: string }) {
  const opener = useContext(OpenCanvasContext);
  if (!opener) return text;
  return splitCanvasRefs(text, opener.folder).map((part, i) => {
    const content = typeof part === "string"
      ? part
      : <CanvasChip canvasRef={part.ref} path={part.path} onOpen={() => opener.open(part.ref)} />;
    // rules-check: allow ts-12-index-key parts of one text never move
    return <Fragment key={i}>{content}</Fragment>;
  });
}
