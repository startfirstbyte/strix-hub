import {
  useEffect,
  useId,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type KeyboardEvent,
  type ReactNode,
} from "react";
import { useQueryClient } from "@tanstack/react-query";
import { foldText, hub, sameLabelName, type Label } from "../../lib/api";
import { rememberLabel } from "../../stores/libraryQueries";
import { Icon } from "../../lib/icons";

export interface LabelPickerProps {
  allLabels: Label[];
  selectedIds: number[];
  providerName: string;
  disabled?: boolean;
  compact?: boolean;
  onToggle: (id: number) => void;
  onLabelCreated: (label: Label) => void;
}

/** The first joint was created in search of a Vietnamese/English mark, keeping the original mark. */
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

export default function LabelPicker({
  allLabels,
  selectedIds,
  providerName,
  disabled = false,
  compact = false,
  onToggle,
  onLabelCreated,
}: LabelPickerProps) {
  const client = useQueryClient();
  const [open, setOpen] = useState(false);
  const [query, setQuery] = useState("");
  const [activeIndex, setActiveIndex] = useState(0);
  const [creating, setCreating] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [alignLeft, setAlignLeft] = useState(false);

  const listboxId = useId();
  const wrapRef = useRef<HTMLDivElement>(null);
  const addBtnRef = useRef<HTMLButtonElement>(null);
  const inputRef = useRef<HTMLInputElement>(null);
  const optRefs = useRef<(HTMLButtonElement | null)[]>([]);

  const selectedSet = useMemo(() => new Set(selectedIds), [selectedIds]);
  const chips = useMemo(
    () => [
      ...allLabels.filter((l) => l.builtin),
      ...allLabels.filter((l) => !l.builtin && selectedSet.has(l.id)),
    ],
    [allLabels, selectedSet],
  );

  const trimmed = query.trim();
  const foldedQuery = foldText(trimmed);

  const suggestions = useMemo(() => {
    const candidates = allLabels.filter((l) => !l.builtin && !selectedSet.has(l.id));
    return foldedQuery
      ? candidates.filter((l) => foldText(l.name).includes(foldedQuery))
      : candidates;
  // eslint-disable-next-line react-hooks/preserve-manual-memoization -- React Compiler is not enabled, so the manual memo applies as written.
  }, [allLabels, selectedSet, foldedQuery]);

  const canCreate =
    trimmed.length >= 1 &&
    trimmed.length <= 30 &&
    !trimmed.includes("\n") &&
    !trimmed.includes("\r") &&
    !allLabels.some((l) => sameLabelName(l.name, trimmed));

  const optionCount = suggestions.length + (canCreate ? 1 : 0);
  const clampedIndex = optionCount === 0 ? -1 : Math.min(Math.max(activeIndex, 0), optionCount - 1);
  const activeOptId = clampedIndex >= 0 ? `${listboxId}-opt-${clampedIndex}` : undefined;

  useEffect(() => {
    // eslint-disable-next-line react-hooks/set-state-in-effect -- a disabled picker must stay closed once re-enabled.
    if (disabled) setOpen(false);
  }, [disabled]);

  useEffect(() => {
    if (!open) return;
    function onMouseDown(e: MouseEvent) {
      if (wrapRef.current && !wrapRef.current.contains(e.target as Node)) {
        setOpen(false);
      }
    }
    document.addEventListener("mousedown", onMouseDown);
    return () => document.removeEventListener("mousedown", onMouseDown);
  }, [open]);

  useLayoutEffect(() => {
    if (!open) return;
    inputRef.current?.focus();
    if (compact) return;
    const wrap = wrapRef.current;
    if (!wrap) return;
    const bounds = (wrap.closest(".dialog, .prov-row, .main") ?? document.documentElement).getBoundingClientRect();
    const rect = wrap.getBoundingClientRect();
    const fitsRightEdge = rect.right - bounds.left >= 288;
    const fitsLeftEdge = bounds.right - rect.left >= 288;
    setAlignLeft(!fitsRightEdge && fitsLeftEdge);
  }, [open, compact]);

  useEffect(() => {
    if (!open || clampedIndex < 0) return;
    optRefs.current[clampedIndex]?.scrollIntoView({ block: "nearest" });
  }, [open, clampedIndex]);

  function openPopover() {
    if (disabled) return;
    setQuery("");
    setError(null);
    setActiveIndex(0);
    setOpen(true);
  }

  function closePopover(refocus: boolean) {
    setOpen(false);
    setQuery("");
    setError(null);
    if (refocus) addBtnRef.current?.focus();
  }

  function chooseSaved(label: Label) {
    onToggle(label.id);
    closePopover(true);
  }

  async function handleCreate() {
    if (!canCreate || creating) return;
    setCreating(true);
    setError(null);
    try {
      const created = await hub.createLabel(trimmed);
      rememberLabel(client, created);
      onLabelCreated(created);
      closePopover(true);
    } catch (err) {
      setError(String(err));
      inputRef.current?.focus();
    } finally {
      setCreating(false);
    }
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
        chooseSaved(suggestions[clampedIndex]);
      } else if (canCreate && (clampedIndex === suggestions.length || optionCount === 1)) {
        void handleCreate();
      }
    }
  }

  const popover = open && (
    <div
      className={compact ? "label-inline" : alignLeft ? "label-pop align-left" : "label-pop"}
      role="dialog"
      aria-label={`Add label to ${providerName}`}
      onKeyDown={(e) => {
        if (e.key === "Escape") {
          e.preventDefault();
          e.stopPropagation();
          closePopover(true);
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
        placeholder="Search or create label…"
        value={query}
        onChange={(e) => {
          setQuery(e.target.value);
          setError(null);
          setActiveIndex(0);
        }}
        onKeyDown={handleInputKeyDown}
      />
      <div id={listboxId} role="listbox" aria-label="Labels">
        {suggestions.length > 0 && <h2>Saved labels</h2>}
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
            onMouseEnter={() => setActiveIndex(i)}
            onClick={() => chooseSaved(l)}
          >
            <span>{renderHighlighted(l.name, foldedQuery)}</span>
          </button>
        ))}
        {suggestions.length > 0 && canCreate && <hr />}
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
            onClick={() => void handleCreate()}
          >
            {Icon.plus(14)}
            <span>{creating ? `Creating "${trimmed}"…` : `Create "${trimmed}"`}</span>
          </button>
        )}
        {optionCount === 0 && (
          <p className="small muted" style={{ margin: 0, padding: "6px 10px" }}>
            {!trimmed
              ? "Type a name to create a new label."
              : trimmed.length > 30
                ? "Label name must be 30 characters or less."
                : "Label already exists."}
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

  const addButton = (
    <button
      ref={addBtnRef}
      type="button"
      className={compact ? (open ? "lab-sm is-add open" : "lab-sm is-add") : open ? "lab add open" : "lab add"}
      aria-haspopup="dialog"
      aria-expanded={open}
      disabled={disabled}
      onClick={() => {
        if (open) closePopover(false);
        else openPopover();
      }}
    >
      {Icon.plus(compact ? 12 : 14)}
      {compact ? "Add" : "Add label"}
    </button>
  );

  return (
    <div ref={compact ? wrapRef : undefined} className={compact ? "prov-pop-sec" : undefined}>
      <div className={compact ? "prov-pop-labs" : "labels-row"}>
        {chips.map((l) => {
          const selected = selectedSet.has(l.id);
          return (
            <button
              key={l.id}
              type="button"
              className={compact ? "lab-sm" : "lab"}
              aria-pressed={selected}
              disabled={disabled}
              title={l.instructions || undefined}
              onClick={() => onToggle(l.id)}
            >
              {selected && <span className="tick">{Icon.check(compact ? 12 : 14)}</span>}
              {l.name}
              {l.writes_code && Icon.edit(compact ? 11 : 14)}
            </button>
          );
        })}
        {compact ? addButton : (
          <span className="add-wrap" ref={wrapRef}>
            {addButton}
            {popover}
          </span>
        )}
      </div>
      {compact && popover}
    </div>
  );
}
