import { convertFileSrc } from "@tauri-apps/api/core";
import { call, enc } from "./client.ts";

export interface CanvasBoard {
  file: string;
  bytes: number;
  modified: number;
  /** The declaration size is <meta name="strix:size" content="1440x1140">; null is the canvas guess by the file name (see Canvas.tsx). */
  width: number | null;
  height: number | null;
  /** Topic group declared in <meta name="strix:group" content="Header">; null boards group by device width. */
  group: string | null;
  /**
   * Changes when what the artboard shows does, so only its own frame reloads. Absent when the app is
   * using an older Hub that was already running on the port.
   */
  version?: string;
}

export interface Canvas {
  version: number;
  pages: { name: string; boards: CanvasBoard[] }[];
}

/** URL for the iframe artboard: `strixcanvas` special protocol, carrying the sandbox CSP header. */
export function canvasUrl(code: string, page: string, file: string, version: number | string): string {
  return `${convertFileSrc(`${code}/${page}/${file}`, "strixcanvas")}?v=${version}`;
}

export const canvasApi = {
  canvas: (code: string) => call<Canvas>("GET", `/rooms/${enc(code)}/canvas`),
  canvasComment: (code: string, page: string, file: string, text: string, selector?: string) =>
    call<{ id: number }>("POST", `/rooms/${enc(code)}/canvas/comments`, { page, file, text, selector }),
};
