import { useCallback, useMemo, useRef, useState, type RefObject } from "react";
import type { Attachment } from "../../../lib/api";
import type { FileRef } from "../../../lib/reply";
import { previewKey, type PreviewItem } from "../preview/previewItem";
import type { useSidePanels } from "./useSidePanels";

/** The preview panel of a room: what it shows, who opens it, and where focus goes. */
export function useRoomPreview(side: ReturnType<typeof useSidePanels>, chatPane: RefObject<HTMLElement | null>) {
  const [preview, setPreview] = useState<{ item: PreviewItem; serial: number } | null>(null);
  const trigger = useRef<Element | null>(null);
  // Set only when the user opens content, so a panel that reappears on its own does not take focus.
  const focusPreview = useRef(false);
  const { open: openPanel } = side;
  const openPreview = useCallback((item: PreviewItem) => {
    // A chip inside the panel is replaced with its content, so Close returns to what first opened the panel.
    const focused = document.activeElement;
    if (!focused?.closest(".pv-panel")) trigger.current = focused;
    focusPreview.current = true;
    setPreview((current) => ({ item, serial: (current?.serial ?? 0) + 1 }));
    openPanel("preview");
  }, [openPanel]);
  const focusOpenedPreview = useCallback((panel: HTMLElement | null) => {
    if (!panel || !focusPreview.current) return;
    focusPreview.current = false;
    panel.focus({ preventScroll: true });
  }, []);
  const openFile = useCallback((file: Attachment) => openPreview({ kind: "file", file }), [openPreview]);
  const openPath = useCallback((file: FileRef) => openPreview({ kind: "local", file }), [openPreview]);
  const activeKey = side.previewOpen && preview ? previewKey(preview.item) : null;
  const opener = useMemo(() => ({ activeKey, open: openPreview }), [activeKey, openPreview]);

  function close() {
    side.close("preview");
    const from = trigger.current;
    // A virtualized chat row takes its button with it, and WebKit leaves the body focused when nothing was.
    if (from instanceof window.HTMLElement && from.isConnected && from !== document.body) from.focus();
    else chatPane.current?.querySelector<HTMLElement>("#msg")?.focus({ preventScroll: true });
  }

  return { shown: preview, opener, panelRef: focusOpenedPreview, openFile, openPath, close };
}
