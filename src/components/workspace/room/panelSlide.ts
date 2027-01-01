// The slide of a panel beside the chat, as the DOM sees it. Which panel slides is decided in sidePanels.ts.
import type { SidePanel } from "./sidePanels";

const SLIDE = { duration: 220, easing: "cubic-bezier(.2, .8, .2, 1)" };

const edges = (el: HTMLElement) => el.getBoundingClientRect();
const widthOf = (el: HTMLElement) => edges(el).right - edges(el).left;

/**
 * The elements that move when `panel` opens or closes, and how far they are from their place while it is hidden.
 * The layout already has the panel in it, so panes keep their widths and artboards are not fitted on every frame.
 */
export function slideOf(panel: SidePanel, main: HTMLElement) {
  const child = (selector: string) => Array.from(main.children).find((el) => el.matches(selector)) as HTMLElement | undefined;
  const splitter = child(".splitter");
  const canvasSplitter = child(".side-panel + .splitter");
  const info = child(".side-panel");
  const canvas = child(".canvas:not([hidden]), .pv-panel");
  if (panel === "info") {
    if (!info) return null;
    // Canvas lies over Room info and uncovers it, with its divider.
    if (canvas) {
      const moving = [canvas, canvasSplitter].filter((el) => el !== undefined);
      return { moving, distance: edges(info).left - edges(canvas).left, cover: canvas };
    }
    return { moving: [info], distance: widthOf(info), cover: null };
  }
  if (!canvas) return null;
  const moving = [splitter, info, canvasSplitter, canvas].filter((el) => el !== undefined);
  // Without Canvas, Room info is at the right edge.
  const distance = edges(canvas).right - (info ? edges(info).right : edges(moving[0]).left);
  return { moving, distance, cover: null };
}

/**
 * Plays a slide. `from` and the end are shares of the panel still hidden, from 0 to 1. A closing slide
 * calls `onClosed` at its end. The returned function stops the slide and gives the share that was
 * hidden then, or null when it had finished.
 */
export function playSlide(
  { moving, distance, cover }: NonNullable<ReturnType<typeof slideOf>>,
  { from, closing, onClosed }: { from: number; closing: boolean; onClosed: () => void },
): () => number | null {
  const to = closing ? 1 : 0;
  const frames = [from * distance, to * distance].map((x) => ({ transform: x ? `translateX(${x}px)` : "translateX(0)" }));
  // The covering pane reaches past the window edge, so no gap opens there while it is over the panel.
  const release = () => { if (cover) Object.assign(cover.style, { marginRight: "", flex: "" }); };
  if (cover) {
    // While opening, a fixed width gives the chat its final width now, not in a jump at the end.
    if (!closing) cover.style.flex = `0 0 ${widthOf(cover) - distance}px`;
    cover.style.marginRight = `${distance}px`;
  }
  const animations = moving.map((el) => el.animate(frames, { ...SLIDE, fill: closing ? "forwards" : "none" }));
  animations[0].onfinish = closing ? onClosed : release;
  return () => {
    const progress = animations[0].effect?.getComputedTiming().progress;
    const hidden = progress != null && progress < 1 ? from + (to - from) * progress : null;
    animations[0].onfinish = null;
    animations.forEach((animation) => animation.cancel());
    release();
    return hidden;
  };
}
