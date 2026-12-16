import { useEffect, useLayoutEffect, type RefObject } from "react";

function fitToContent(input: HTMLTextAreaElement | null) {
  if (!input) return;
  input.style.height = "auto";
  // CSS max-height caps the growth; past it the textarea scrolls on its own.
  if (input.scrollHeight) input.style.height = `${input.scrollHeight}px`;
}

/**
 * The composer floats over the timeline: grow the textarea with the draft, and publish the dock height on the
 * chat shell so the timeline keeps its last message above it.
 */
export function useComposerDock(
  dock: RefObject<HTMLDivElement | null>,
  input: RefObject<HTMLTextAreaElement | null>,
  text: string,
) {
  useLayoutEffect(() => fitToContent(input.current), [input, text]);

  useEffect(() => {
    const element = dock.current;
    const shell = element?.parentElement;
    if (!element || !shell) return;
    let width = element.offsetWidth;
    let frame = 0;
    function publish(box: HTMLDivElement, root: HTMLElement) {
      // Dragging the splitter rewraps the draft, so its height has to follow.
      if (box.offsetWidth !== width) {
        width = box.offsetWidth;
        fitToContent(input.current);
      }
      if (box.offsetHeight) root.style.setProperty("--dock-height", `${box.offsetHeight}px`);
      const scroller = root.querySelector<HTMLElement>(".scroll");
      const gutter = scroller ? (scroller.offsetWidth - scroller.clientWidth) / 2 : 0;
      if (gutter >= 0) root.style.setProperty("--scroll-gutter", `${gutter}px`);
    }
    // Written on the next frame: the new padding resizes the timeline, which has its own observer.
    const observer = new ResizeObserver(() => {
      if (frame) cancelAnimationFrame(frame);
      frame = requestAnimationFrame(() => publish(element, shell));
    });
    observer.observe(element, { box: "border-box" });
    return () => {
      if (frame) cancelAnimationFrame(frame);
      observer.disconnect();
    };
  }, [dock, input]);
}
