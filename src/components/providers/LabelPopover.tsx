import { useEffect, useId, useLayoutEffect, useMemo, useRef, useState, type CSSProperties, type KeyboardEvent, type ReactNode, type RefObject } from "react";
import { foldText, sameLabelName, type Label } from "../../lib/api";
import { Icon } from "../../lib/icons";

/** Mark the first match of the folded query. Matching ignores case and diacritics; the name keeps its own. */
function renderHighlighted(name: string, foldedQuery: string): ReactNode {
  if (!foldedQuery) return name;
  const spans: { start: number; end: number; ch: string }[] = [];
  let pos = 0;
  for (const cp of name) {
    const nextPos = pos + cp.length;
    const folded = foldText(cp);
    if (!folded) {
      if (spans.length > 0) spans[spans.length - 1].end = nextPos;
    } else {
      for (const fc of folded) {
        spans.push({ start: pos, end: nextPos, ch: fc });
      }
    }
    pos = nextPos;
  }
  const foldedName = spans.map((s) => s.ch).join("");
  const idx = foldedName.indexOf(foldedQuery);
  if (idx < 0) return name;
  const matchStart = spans[idx].start;
  const matchEnd = spans[idx + foldedQuery.length - 1].end;
  return (
    <>
      {name.slice(0, matchStart)}
      <mark>{name.slice(matchStart, matchEnd)}</mark>
      {name.slice(matchEnd)}
    </>
  );
}

function emptyListMessage(name: string): string {
  if (!name) return "Type a name to create a new label.";
  if (name.length > 30) return "Label name must be 30 characters or less.";
  return "Label already exists.";
}

/** A new label needs one line of at most 30 characters that no saved label has. */
function canCreateLabel(name: string, allLabels: Label[]): boolean {
  return name.length >= 1 &&
    name.length <= 30 &&
    !name.includes("\n") &&
    !name.includes("\r") &&
    !allLabels.some((l) => sameLabelName(l.name, name));
}

function popoverClass(compact: boolean, alignLeft: boolean): string {
  if (compact) return "lab-menu";
  return alignLeft ? "label-pop align-left" : "label-pop";
}

const MENU_HEIGHT = 260;

/** Fixed coordinates under the anchor, or above it near the window's end, so the scrolling menu around it never clips the list. */
function menuPosition(anchor: DOMRect): CSSProperties {
  const below = window.innerHeight - anchor.bottom;
  const left = Math.max(8, Math.min(anchor.left, window.innerWidth - 216));
  return below < MENU_HEIGHT && anchor.top > below
    ? { left, bottom: window.innerHeight - anchor.top + 4 }
    : { left, top: anchor.bottom + 4 };
}

/** Search, choose or create a label. Mounted only while open, so each opening starts with an empty search. */
export default function LabelPopover({
  allLabels, candidates, selectedSet, providerName, compact, alignLeft, anchorRef, creating, error, inputRef,
  onClearError, onClose, onChoose, onCreate,
}: {
  allLabels: Label[];
  candidates: Label[];
  selectedSet: ReadonlySet<number>;
  providerName: string;
  compact: boolean;
  alignLeft: boolean;
  anchorRef: RefObject<HTMLButtonElement | null>;
  creating: boolean;
  error: string | null;
  inputRef: RefObject<HTMLInputElement | null>;
  onClearError: () => void;
  onClose: () => void;
  onChoose: (label: Label) => void;
  onCreate: (name: string) => void;
}) {
  const [query, setQuery] = useState("");
  const [activeIndex, setActiveIndex] = useState(0);
  const listboxId = useId();
  const optRefs = useRef<(HTMLButtonElement | null)[]>([]);
  const className = popoverClass(compact, alignLeft);

  const trimmed = query.trim();
  const foldedQuery = foldText(trimmed);

  const suggestions = useMemo(() => {
    return foldedQuery ? candidates.filter((l) => foldText(l.name).includes(foldedQuery)) : candidates;
  // eslint-disable-next-line react-hooks/preserve-manual-memoization -- React Compiler is not enabled, so the manual memo applies as written.
  }, [candidates, foldedQuery]);

  const canCreate = canCreateLabel(trimmed, allLabels);

  const optionCount = suggestions.length + (canCreate ? 1 : 0);
  const clampedIndex = optionCount === 0 ? -1 : Math.min(Math.max(activeIndex, 0), optionCount - 1);
  const activeOptId = clampedIndex >= 0 ? `${listboxId}-opt-${clampedIndex}` : undefined;

  const [position, setPosition] = useState<CSSProperties>();
  useLayoutEffect(() => {
    const anchor = anchorRef.current;
    if (!compact || !anchor) return;
    const place = () => setPosition(menuPosition(anchor.getBoundingClientRect()));
    place();
    window.addEventListener("resize", place);
    document.addEventListener("scroll", place, true);
    // A room update can grow a row above the anchor, which resizes the surrounding menu.
    const around = anchor.closest(".prov-pop");
    const observer = around && typeof ResizeObserver !== "undefined" ? new ResizeObserver(place) : null;
    if (around) observer?.observe(around);
    return () => {
      window.removeEventListener("resize", place);
      document.removeEventListener("scroll", place, true);
      observer?.disconnect();
    };
  }, [compact, anchorRef]);

  useEffect(() => {
    if (clampedIndex < 0) return;
    optRefs.current[clampedIndex]?.scrollIntoView({ block: "nearest" });
  }, [clampedIndex]);

  function create() {
    if (canCreate && !creating) onCreate(trimmed);
  }

  function handleInputKeyDown(e: KeyboardEvent<HTMLInputElement>) {
    if (e.key === "ArrowDown") {
      e.preventDefault();
      if (optionCount > 0) setActiveIndex((clampedIndex + 1) % optionCount);
      return;
    }
    if (e.key === "ArrowUp") {
      e.preventDefault();
      if (optionCount > 0) setActiveIndex((clampedIndex - 1 + optionCount) % optionCount);
      return;
    }
    if (e.key === "Enter" && !e.nativeEvent.isComposing) {
      e.preventDefault();
      if (clampedIndex >= 0 && clampedIndex < suggestions.length) {
        const label = suggestions[clampedIndex];
        if (compact && selectedSet.has(label.id)) onClose();
        else onChoose(label);
      } else if (canCreate && (clampedIndex === suggestions.length || optionCount === 1)) {
        create();
      }
    }
  }

  return (
    <div
      className={className}
      style={position}
      role="dialog"
      aria-label={`Add label to ${providerName}`}
      onKeyDown={(e) => {
        if (e.key === "Escape") {
          e.preventDefault();
          e.stopPropagation();
          onClose();
        }
      }}
    >
      <input
        ref={inputRef}
        type="text"
        role="combobox"
        aria-expanded={true}
        aria-controls={listboxId}
        aria-activedescendant={activeOptId}
        aria-label="Label name"
        placeholder={compact ? "Find or create…" : "Search or create label…"}
        value={query}
        onChange={(e) => {
          setQuery(e.target.value);
          onClearError();
          setActiveIndex(0);
        }}
        onKeyDown={handleInputKeyDown}
      />
      <div id={listboxId} role="listbox" aria-label="Labels">
        {!compact && suggestions.length > 0 && <h2>Saved labels</h2>}
        {suggestions.map((l, i) => (
          <button
            key={l.id}
            id={`${listboxId}-opt-${i}`}
            ref={(el) => {
              optRefs.current[i] = el;
            }}
            type="button"
            className="label-opt"
            role="option"
            aria-selected={clampedIndex === i}
            aria-checked={compact ? selectedSet.has(l.id) : undefined}
            onMouseEnter={() => setActiveIndex(i)}
            onClick={() => onChoose(l)}
          >
            {compact && <span className="lab-check">{selectedSet.has(l.id) && Icon.check(12)}</span>}
            <span>{renderHighlighted(l.name, foldedQuery)}</span>
          </button>
        ))}
        {!compact && suggestions.length > 0 && canCreate && <hr />}
        {canCreate && (
          <button
            id={`${listboxId}-opt-${suggestions.length}`}
            ref={(el) => {
              optRefs.current[suggestions.length] = el;
            }}
            type="button"
            className="label-opt"
            role="option"
            aria-selected={clampedIndex === suggestions.length}
            disabled={creating}
            onMouseEnter={() => setActiveIndex(suggestions.length)}
            onClick={() => create()}
          >
            {Icon.plus(14)}
            <span>{creating ? `Creating "${trimmed}"…` : `Create "${trimmed}"`}</span>
          </button>
        )}
        {optionCount === 0 && (
          <p className="small muted" style={{ margin: 0, padding: "6px 10px" }}>
            {emptyListMessage(trimmed)}
          </p>
        )}
      </div>
      {error && (
        <p className="err" role="alert">
          {error}
        </p>
      )}
    </div>
  );
}
