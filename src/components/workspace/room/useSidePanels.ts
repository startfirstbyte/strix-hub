import { useCallback, useEffect, useEffectEvent, useLayoutEffect, useMemo, useRef, useState, type RefObject } from "react";
import { loadSidePanels, saveSidePanels } from "../../../lib/viewMemory";
import {
  BOTH_PANELS_MIN_WIDTH, canvasDropped, closePanel, finishClosing, openPanel, parseOpenedPanels, shownPanels, slidingPanel,
  type SidePanel, type SidePanels,
} from "./sidePanels";
import { playSlide, slideOf } from "./panelSlide";

/** Room info and Canvas beside the chat: which ones show, and the slide when one opens or closes. */
export function useSidePanels(
  code: string,
  chatPane: RefObject<HTMLElement | null>,
  onCanvasClosed: () => void,
  hideProjectPanels = false,
) {
  // Restored panels are there from the first frame, so they do not slide in.
  const [panels, setPanels] = useState<SidePanels>(() => ({ opened: parseOpenedPanels(loadSidePanels(code)), closing: null }));
  const [canvasFull, setCanvasFull] = useState(false);
  const [bothFit, setBothFit] = useState(false);
  const effectivePanels = useMemo<SidePanels>(
    () => (hideProjectPanels
      ? {
        opened: panels.opened.filter((panel) => panel === "preview"),
        closing: panels.closing === "preview" ? "preview" : null,
      }
      : panels),
    [hideProjectPanels, panels],
  );
  const effectiveCanvasFull = !hideProjectPanels && canvasFull;
  useEffect(
    () => saveSidePanels(code, effectivePanels.opened.filter((panel) => panel !== "preview")),
    [code, effectivePanels.opened],
  );
  const settled = useRef({ panels: effectivePanels, canvasFull: effectiveCanvasFull, shown: shownPanels(effectivePanels, bothFit) });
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
    const after = { panels: effectivePanels, canvasFull: effectiveCanvasFull, shown: shownPanels(effectivePanels, bothFit) };
    settled.current = after;
    const resumed = interrupted.current;
    interrupted.current = null;

    const { closing } = effectivePanels;
    // A sliding Canvas is reported by finishClose instead. Closing another panel can also drop Canvas behind it.
    if (canvasDropped(before.panels, effectivePanels)) {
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
    const panel = slidingPanel(before, after);
    const main = chatPane.current?.parentElement;
    const slide = panel && main ? slideOf(panel, main) : null;
    if (!panel || !slide || !slide.moving[0].animate || window.matchMedia("(prefers-reduced-motion: reduce)").matches) {
      if (closing) finishClose();
      return;
    }

    // Unless it resumes an interrupted slide, a closing panel starts fully shown and an opening one fully hidden.
    const start = closing ? 0 : 1;
    const from = resumed?.panel === panel ? resumed.hidden : start;
    const stop = playSlide(slide, { from, closing: closing !== null, onClosed: finishClose });
    return () => {
      const hidden = stop();
      if (hidden !== null) interrupted.current = { panel, hidden };
    };
  }, [effectivePanels, effectiveCanvasFull, bothFit, chatPane]);

  const open = useCallback((panel: SidePanel) => {
    if (hideProjectPanels && panel !== "preview") return;
    // An expanded Canvas covers Room info.
    if (panel !== "canvas") setCanvasFull(false);
    setPanels((current) => openPanel(current, panel));
  }, [hideProjectPanels]);
  const close = useCallback((panel: SidePanel) => {
    setPanels((current) => closePanel(current, panel, bothFit));
  }, [bothFit]);

  const shown = shownPanels(effectivePanels, bothFit);
  const infoOpen = shown.includes("info") && !effectiveCanvasFull;
  const canvasOpen = shown.includes("canvas");
  const previewOpen = shown.includes("preview");
  const previewVisible = previewOpen || effectivePanels.closing === "preview";
  const infoVisible = infoOpen || effectivePanels.closing === "info";
  const canvasVisible = canvasOpen || effectivePanels.closing === "canvas";

  function toggleCanvasFull() {
    if (!canvasOpen) return;
    // Last opened, so a window that gets narrow keeps showing the expanded Canvas.
    setPanels((current) => openPanel(current, "canvas"));
    setCanvasFull(!effectiveCanvasFull);
  }

  return {
    infoOpen, infoVisible, previewOpen, previewVisible, canvasOpen, canvasVisible, canvasFull: effectiveCanvasFull, toggleCanvasFull, open, close,
    /** Canvas stays mounted behind Room info, so it keeps its page, zoom and comment draft. */
    canvasMounted: canvasVisible || effectivePanels.opened.includes("canvas"),
    /** The chat is narrow: Canvas takes the rest, or Room info is open in a small window. */
    chatCompact: canvasVisible || previewVisible || (infoVisible && !bothFit),
  };
}
