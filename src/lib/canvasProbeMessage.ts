/** What the artboard probe (`src/canvas-probe/probe.js`) posts to the canvas, one field per message. */
type ProbePayloads = {
  /** Content size of the artboard, and whether it has scripts or event handlers to play with. */
  strixSize: { live: boolean; w: number; h: number };
  /** A Ctrl/Cmd or pinch wheel inside the artboard, at a point in its own coordinates. */
  strixWheel: { dy: number; x: number; y: number };
  /** Escape, or a zoom key pressed with Ctrl/Cmd. */
  strixKey: string;
};

export type ProbeMessage = { [K in keyof ProbePayloads]: Pick<ProbePayloads, K> }[keyof ProbePayloads];

type Unchecked<T> = T extends object ? { [K in keyof T]?: unknown } : unknown;

/** The same fields as they arrive. An artboard's own scripts can post anything, so no value is trusted. */
export type ReceivedProbeMessage = { [K in keyof ProbePayloads]?: Unchecked<ProbePayloads[K]> };
