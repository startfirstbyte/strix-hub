import type { MermaidConfig } from "mermaid";

// Mermaid is loaded on first use, so chats without a diagram never download it.
// The SVG is shown through an <img> data URL, not injected into the page: an image cannot run
// scripts or fetch resources, and the CSP already allows `img-src data:`.

/** Longest diagram source rendered as a graph. Longer text stays a code block. */
export const MAX_GRAPH_SOURCE = 20_000;

export function isMermaidLang(lang: string | undefined): boolean {
  return (lang ?? "").trim().split(/\s+/)[0].toLowerCase() === "mermaid";
}

export function canRenderGraph(code: string): boolean {
  return code.trim().length > 0 && code.length <= MAX_GRAPH_SOURCE;
}

export interface GraphImage {
  url: string;
  width: number;
  height: number;
}

/** Wraps an SVG in a data URL and reads its natural size from the `viewBox`. */
export function graphImage(svg: string): GraphImage | null {
  const box = /viewBox="\s*[-\d.]+[\s,]+[-\d.]+[\s,]+([\d.]+)[\s,]+([\d.]+)\s*"/.exec(svg);
  const width = box ? Number(box[1]) : 0;
  const height = box ? Number(box[2]) : 0;
  if (!(width > 0 && height > 0)) return null;
  return { url: `data:image/svg+xml;charset=utf-8,${encodeURIComponent(svg)}`, width, height };
}

export const ZOOM_MIN = 0.6;
export const ZOOM_MAX = 2;
const ZOOM_STEP = 0.2;

export type ZoomAction = "in" | "out" | "reset";

export function zoomLevel(level: number, action: ZoomAction): number {
  const next = action === "reset" ? 1 : level + (action === "in" ? ZOOM_STEP : -ZOOM_STEP);
  return Math.min(ZOOM_MAX, Math.max(ZOOM_MIN, Math.round(next * 100) / 100));
}

let counter = 0;

const THEME_VARIABLES: Record<string, string> = {
  background: "--surface",
  primaryColor: "--accent-soft",
  primaryBorderColor: "--accent",
  primaryTextColor: "--ink",
  lineColor: "--ink-2",
  secondaryColor: "--sunk",
  tertiaryColor: "--ground",
  textColor: "--ink",
};

/** Colors must be real values here: an image cannot read the page's CSS variables. */
function themeVariables(): Record<string, string> {
  const style = getComputedStyle(document.documentElement);
  const out: Record<string, string> = { fontFamily: style.getPropertyValue("--font-sans").trim() || "sans-serif" };
  for (const [name, variable] of Object.entries(THEME_VARIABLES)) {
    const value = style.getPropertyValue(variable).trim();
    if (value) out[name] = value;
  }
  return out;
}

/** Mermaid settings that do not depend on the current theme. */
export const MERMAID_OPTIONS = {
  startOnLoad: false,
  securityLevel: "strict",
  theme: "base",
  // Otherwise Mermaid draws its own error picture for invalid source and leaves that node in
  // `document.body` after it throws, once per attempt. The chat shows the source instead.
  suppressErrorRendering: true,
  // Plain SVG text: an <img> cannot show <foreignObject> labels in every WebView, and HTML labels
  // hold `<br>` and `&nbsp;`, which make the SVG invalid XML so the image does not load at all.
  // Mermaid 12 reads only this root setting; `flowchart.htmlLabels` is deprecated and overridden.
  htmlLabels: false,
  flowchart: { useMaxWidth: false },
  sequence: { useMaxWidth: false },
  state: { useMaxWidth: false },
} satisfies MermaidConfig;

/** Renders Mermaid source to an SVG string. Rejects when the source is invalid. */
export async function renderMermaid(code: string): Promise<string> {
  const { default: mermaid } = await import("mermaid");
  mermaid.initialize({ ...MERMAID_OPTIONS, themeVariables: themeVariables() });
  const { svg } = await mermaid.render(`strix-graph-${++counter}`, code);
  // An image that is not well-formed XML shows nothing, so show the source instead.
  if (new DOMParser().parseFromString(svg, "image/svg+xml").querySelector("parsererror")) {
    throw new Error("The diagram is not valid SVG.");
  }
  return svg;
}
