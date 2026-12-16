import { useLayoutEffect, useState, type RefObject } from "react";
import { defaultRangeExtractor, useVirtualizer, type Range } from "@tanstack/react-virtual";

/** A typical short message. Every mounted row is measured, so this only sizes rows not seen yet. */
const ESTIMATED_ROW_HEIGHT = 90;
/** Matches the flex gap of `.timeline`. */
const ROW_GAP = 14;
const OVERSCAN = 8;

/**
 * Mounts only the timeline rows near the viewport. A row the reader has clicked or focused stays mounted,
 * so its raw toggle, opened task, dialog and focus survive scrolling away.
 */
export function useVirtualRows(
  items: readonly { key: string }[],
  scroller: RefObject<HTMLDivElement | null>,
  stickRef: RefObject<boolean>,
) {
  const [keptKeys] = useState(() => new Set<string>());

  function rangeWithKeptRows(range: Range) {
    const indexes = defaultRangeExtractor(range);
    if (!keptKeys.size) return indexes;
    const all = new Set(indexes);
    items.forEach((item, index) => {
      if (keptKeys.has(item.key)) all.add(index);
    });
    return [...all].sort((a, b) => a - b);
  }

  // eslint-disable-next-line react-hooks/incompatible-library -- the React Compiler is not used, and the virtualizer's functions are not passed to memoized children.
  const virtualizer = useVirtualizer({
    count: items.length,
    getScrollElement: () => scroller.current,
    getItemKey: (index) => items[index].key,
    estimateSize: () => ESTIMATED_ROW_HEIGHT,
    gap: ROW_GAP,
    overscan: OVERSCAN,
    rangeExtractor: rangeWithKeptRows,
  });

  // The default skips rows re-measured while scrolling up, so a diagram or image that loads above
  // the viewport would push the text being read.
  virtualizer.shouldAdjustScrollPositionOnItemSizeChange = (row, _delta, instance) =>
    row.end <= (instance.scrollOffset ?? 0);

  // Measuring rows changes the total height. Follow it before the browser reports a scroll position
  // that looks as if the reader had left the bottom.
  const totalSize = virtualizer.getTotalSize();
  useLayoutEffect(() => {
    const el = scroller.current;
    if (el && stickRef.current) el.scrollTop = el.scrollHeight;
  }, [totalSize, scroller, stickRef]);

  return {
    rows: virtualizer.getVirtualItems(),
    totalSize,
    measureRow: virtualizer.measureElement,
    keepRow: (key: string) => keptKeys.add(key),
  };
}
