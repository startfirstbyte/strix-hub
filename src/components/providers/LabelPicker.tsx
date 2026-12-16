import {
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
} from "react";
import { useQueryClient } from "@tanstack/react-query";
import { hub, type Label } from "../../lib/api";
import { rememberLabel } from "../../stores/libraryQueries";
import { Icon } from "../../lib/icons";
import LabelPopover from "./LabelPopover";

export interface LabelPickerProps {
  allLabels: Label[];
  selectedIds: number[];
  providerName: string;
  disabled?: boolean;
  compact?: boolean;
  onToggle: (id: number) => void;
  onLabelCreated: (label: Label) => void;
}

/** Built-in labels that a compact picker always shows. The rest wait in its menu. */
const PINNED_LABELS = ["Planning", "Code", "Design", "Code review"];
const isPinned = (label: Label) => label.builtin && PINNED_LABELS.includes(label.name);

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
  const [creating, setCreating] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [alignLeft, setAlignLeft] = useState(false);

  const wrapRef = useRef<HTMLDivElement>(null);
  const addBtnRef = useRef<HTMLButtonElement>(null);
  const inputRef = useRef<HTMLInputElement>(null);
  // Changes on each opening, so a late create result leaves a popover opened since then alone.
  const openingRef = useRef(0);

  const selectedSet = useMemo(() => new Set(selectedIds), [selectedIds]);
  const chips = useMemo(() => {
    const always = compact ? isPinned : (l: Label) => l.builtin;
    return [
      ...allLabels.filter(always),
      ...allLabels.filter((l) => !always(l) && selectedSet.has(l.id)),
    ];
  }, [allLabels, selectedSet, compact]);
  // The compact menu is a checklist of everything off the row; the wide popover offers what is not chosen yet.
  const candidates = useMemo(
    () => allLabels.filter((l) => (compact ? !isPinned(l) : !l.builtin && !selectedSet.has(l.id))),
    [allLabels, selectedSet, compact],
  );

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

  function openPopover() {
    if (disabled) return;
    openingRef.current += 1;
    setError(null);
    setOpen(true);
  }

  function closePopover(refocus: boolean) {
    setOpen(false);
    setError(null);
    if (refocus) addBtnRef.current?.focus();
  }

  function chooseSaved(label: Label) {
    onToggle(label.id);
    closePopover(true);
  }

  async function handleCreate(name: string) {
    const opening = openingRef.current;
    setCreating(true);
    setError(null);
    try {
      const created = await hub.createLabel(name);
      rememberLabel(client, created);
      onLabelCreated(created);
      if (openingRef.current === opening) closePopover(true);
    } catch (err) {
      if (openingRef.current !== opening) return;
      setError(String(err));
      inputRef.current?.focus();
    } finally {
      setCreating(false);
    }
  }

  const popover = open && (
    <LabelPopover
      allLabels={allLabels}
      candidates={candidates}
      selectedSet={selectedSet}
      providerName={providerName}
      compact={compact}
      alignLeft={alignLeft}
      anchorRef={addBtnRef}
      creating={creating}
      error={error}
      inputRef={inputRef}
      onClearError={() => setError(null)}
      onClose={() => closePopover(true)}
      onChoose={chooseSaved}
      onCreate={(name) => void handleCreate(name)}
    />
  );

  const addClass = compact ? "lab-sm is-add" : "lab add";
  const addButton = (
    <button
      ref={addBtnRef}
      type="button"
      className={open ? `${addClass} open` : addClass}
      aria-haspopup="dialog"
      aria-label={compact ? `More labels for ${providerName}` : undefined}
      title={compact ? "More labels" : undefined}
      aria-expanded={open}
      disabled={disabled}
      onClick={() => {
        if (open) closePopover(false);
        else openPopover();
      }}
    >
      {Icon.plus(compact ? 12 : 14)}
      {!compact && "Add label"}
    </button>
  );

  return (
    <div ref={compact ? wrapRef : undefined}>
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
              {selected && !compact && <span className="tick">{Icon.check(14)}</span>}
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
