import { useLayoutEffect, useState, type RefObject } from "react";
import {
  defaultRangeExtractor, measureElement, observeElementRect, useVirtualizer, type Range, type Virtualizer,
} from "@tanstack/react-virtual";

/** A typical short message. Every mounted row is measured, so this only sizes rows not seen yet. */
const ESTIMATED_ROW_HEIGHT = 90;
/** Matches the flex gap of `.timeline`. */
const ROW_GAP = 14;
const OVERSCAN = 8;

/**
 * A `display: none` chat (the full-screen Canvas) reports no size. Keep the last one, or every row would
 * unmount and lose its state.
 */
const observeShownRect: typeof observeElementRect = (instance, onRect) =>
  observeElementRect(instance, (rect) => {
    if (rect.height !== 0) onRect(rect);
  });

function measureShownRow(element: Element, entry: ResizeObserverEntry | undefined, instance: Virtualizer<HTMLDivElement, Element>) {
  const size = measureElement(element, entry, instance);
  if (size > 0) return size;
  const index = instance.indexFromElement(element);
  return instance.itemSizeCache.get(instance.options.getItemKey(index)) ?? instance.options.estimateSize(index);
}

/**
 * Whether to move the scroll position by a row's change in height. A first measurement only replaces the
 * estimate, so it counts when the row starts above the viewport. A later one counts when the whole row is
 * above, so a row that grows across the top edge does not drag the text down.
 */
export function keepsReadingPosition(row: { start: number; end: number }, scrollOffset: number, measuredBefore: boolean) {
  return measuredBefore ? row.end <= scrollOffset : row.start < scrollOffset;
}

/**
 * Mounts only the timeline rows near the viewport. A row the reader has clicked or focused stays mounted,
 * so its raw toggle, opened task, dialog and focus survive scrolling away.
 */
export function useVirtualRows(
  items: readonly { key: string }[],
  scroller: RefObject<HTMLDivElement | null>,
  stickRef: RefObject<boolean>,
) {
  const [keptKeys, setKeptKeys] = useState<ReadonlySet<string>>(() => new Set());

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
    observeElementRect: observeShownRect,
    measureElement: measureShownRow,
  });

  // The library's default skips rows re-measured while scrolling up, so a diagram or image that loads
  // above the viewport would push the text being read.
  useLayoutEffect(() => {
    virtualizer.shouldAdjustScrollPositionOnItemSizeChange = (row, _delta, instance) =>
      keepsReadingPosition(row, instance.scrollOffset ?? 0, instance.itemSizeCache.has(row.key));
  }, [virtualizer]);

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
    keepRow: (key: string) => setKeptKeys((keys) => keys.has(key) ? keys : new Set(keys).add(key)),
  };
}
