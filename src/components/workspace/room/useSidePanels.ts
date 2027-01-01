import { useCallback, useEffect, useEffectEvent, useLayoutEffect, useRef, useState, type RefObject } from "react";
import { loadSidePanels, saveSidePanels } from "../../../lib/viewMemory";
import {
  BOTH_PANELS_MIN_WIDTH, closePanel, finishClosing, openPanel, parseOpenedPanels, shownPanels,
  type SidePanel, type SidePanels,
} from "./sidePanels";

const SLIDE = { duration: 220, easing: "cubic-bezier(.2, .8, .2, 1)" };

const edges = (el: HTMLElement) => el.getBoundingClientRect();
const widthOf = (el: HTMLElement) => edges(el).right - edges(el).left;

/**
 * The elements that move when `panel` opens or closes, and how far they are from their place while it is hidden.
 * The layout already has the panel in it, so panes keep their widths and artboards are not fitted on every frame.
 */
function slideOf(panel: SidePanel, main: HTMLElement) {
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

/** Room info and Canvas beside the chat: which ones show, and the slide when one opens or closes. */
export function useSidePanels(code: string, chatPane: RefObject<HTMLElement | null>, onCanvasClosed: () => void) {
  // Restored panels are there from the first frame, so they do not slide in.
  const [panels, setPanels] = useState<SidePanels>(() => ({ opened: parseOpenedPanels(loadSidePanels(code)), closing: null }));
  useEffect(() => saveSidePanels(code, panels.opened.filter((panel) => panel !== "preview")), [code, panels.opened]);
  const [canvasFull, setCanvasFull] = useState(false);
  const [bothFit, setBothFit] = useState(false);
  const settled = useRef({ panels, canvasFull, shown: shownPanels(panels, bothFit) });
  /** How much of an interrupted slide was still hidden, from 0 to 1, so the next one starts there. */
  const interrupted = useRef<{ panel: SidePanel; hidden: number } | null>(null);

  useLayoutEffect(() => {
    const main = chatPane.current?.parentElement;
    if (!main) return;
    const measure = () => setBothFit(main.clientWidth >= BOTH_PANELS_MIN_WIDTH);
    measure();
    const observer = new ResizeObserver(measure);
    observer.observe(main);
    return () => observer.disconnect();
  }, [chatPane]);

  const notifyCanvasClosed = useEffectEvent(onCanvasClosed);

  useLayoutEffect(() => {
    const before = settled.current;
    const shown = shownPanels(panels, bothFit);
    settled.current = { panels, canvasFull, shown };
    const resumed = interrupted.current;
    interrupted.current = null;

    const { closing } = panels;
    // A sliding Canvas is reported by finishClose instead. Closing another panel can also drop Canvas behind it.
    if (closing !== "canvas" && before.panels.opened.includes("canvas") && !panels.opened.includes("canvas")) {
      setCanvasFull(false);
      notifyCanvasClosed();
    }
    const finishClose = () => {
      if (closing === "canvas") {
        setCanvasFull(false);
        notifyCanvasClosed();
      }
      setPanels(finishClosing);
    };
    const opening = shown.find((panel) => !before.shown.includes(panel));
    const panel = closing ?? opening;
    // A resized window or an expanded Canvas also changes what shows, but nobody opened or closed a panel.
    const swapping = (opening === "preview" && before.shown.includes("canvas"))
      || (opening === "canvas" && before.shown.includes("preview"));
    const asked = !swapping && before.panels !== panels && before.canvasFull === canvasFull;
    const main = chatPane.current?.parentElement;
    const slide = asked && panel && main ? slideOf(panel, main) : null;
    if (!panel || !slide || !slide.moving[0].animate || window.matchMedia("(prefers-reduced-motion: reduce)").matches) {
      if (closing) finishClose();
      return;
    }

    const { moving, distance, cover } = slide;
    // Unless it resumes an interrupted slide, a closing panel starts fully shown and an opening one fully hidden.
    const start = closing ? 0 : 1;
    const from = resumed?.panel === panel ? resumed.hidden : start;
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
    animations[0].onfinish = closing ? finishClose : release;
    return () => {
      const progress = animations[0].effect?.getComputedTiming().progress;
      if (progress != null && progress < 1) interrupted.current = { panel, hidden: from + (to - from) * progress };
      animations[0].onfinish = null;
      animations.forEach((animation) => animation.cancel());
      release();
    };
  }, [panels, canvasFull, bothFit, chatPane]);

  const open = useCallback((panel: SidePanel) => {
    // An expanded Canvas covers Room info.
    if (panel !== "canvas") setCanvasFull(false);
    setPanels((current) => openPanel(current, panel));
  }, []);
  const close = useCallback((panel: SidePanel) => {
    setPanels((current) => closePanel(current, panel, bothFit));
  }, [bothFit]);

  const shown = shownPanels(panels, bothFit);
  const infoOpen = shown.includes("info") && !canvasFull;
  const canvasOpen = shown.includes("canvas");
  const previewOpen = shown.includes("preview");
  const previewVisible = previewOpen || panels.closing === "preview";
  const infoVisible = infoOpen || panels.closing === "info";
  const canvasVisible = canvasOpen || panels.closing === "canvas";

  function toggleCanvasFull() {
    if (!canvasOpen) return;
    // Last opened, so a window that gets narrow keeps showing the expanded Canvas.
    setPanels((current) => openPanel(current, "canvas"));
    setCanvasFull(!canvasFull);
  }

  return {
    infoOpen, infoVisible, previewOpen, previewVisible, canvasOpen, canvasVisible, canvasFull, toggleCanvasFull, open, close,
    /** Canvas stays mounted behind Room info, so it keeps its page, zoom and comment draft. */
    canvasMounted: canvasVisible || panels.opened.includes("canvas"),
    /** The chat is narrow: Canvas takes the rest, or Room info is open in a small window. */
    chatCompact: canvasVisible || previewVisible || (infoVisible && !bothFit),
  };
}
