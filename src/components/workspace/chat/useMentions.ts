import { useEffect, useLayoutEffect, useRef, useState, type KeyboardEvent, type RefObject } from "react";
import type { Member } from "../../../lib/api";

/** Find the `@query` token right in front of the pointer (at the beginning of the line or behind the white space). */
function matchMention(value: string, pos: number): { start: number; end: number; query: string } | null {
  const clamped = Math.max(0, Math.min(pos, value.length));
  const before = value.slice(0, clamped);
  const m = /(?:^|\s)@([^\s]*)$/.exec(before);
  if (!m) return null;
  const start = m.index + (m[0].startsWith("@") ? 0 : 1);
  return { start, end: clamped, query: m[1] };
}

export function useMentions({
  text,
  isLabels,
  providers,
  inputRef,
  onEdit,
}: {
  text: string;
  isLabels?: boolean;
  providers: Member[];
  inputRef: RefObject<HTMLTextAreaElement | null>;
  onEdit: (value: string) => void;
}) {
  const [cursor, setCursor] = useState(0);
  const [suggestIdx, setSuggestIdx] = useState(0);
  const [dismissedStart, setDismissedStart] = useState<number | null>(null);
  const pendingCursor = useRef<number | null>(null);

  const mention = isLabels ? matchMention(text, cursor) : null;
  const suggestMatches = mention
    ? providers.filter((m) => m.label.toLowerCase().startsWith(mention.query.toLowerCase()))
    : [];
  const isDismissed = mention !== null && dismissedStart === mention.start;
  const suggestOpen = !!isLabels && !!mention && !isDismissed && suggestMatches.length > 0;
  const activeSuggestIdx = suggestMatches.length > 0 ? Math.min(suggestIdx, suggestMatches.length - 1) : 0;

  useLayoutEffect(() => {
    const pos = pendingCursor.current;
    if (pos === null) return;
    pendingCursor.current = null;
    const el = inputRef.current;
    if (!el) return;
    el.focus();
    el.setSelectionRange(pos, pos);
  }, [text, cursor, inputRef]);

  const mentionStart = mention?.start ?? null;
  useEffect(() => {
    if (dismissedStart !== null && mentionStart !== dismissedStart) {
      // eslint-disable-next-line react-hooks/set-state-in-effect -- forgets an Escape once the caret leaves that mention.
      setDismissedStart(null);
    }
  }, [dismissedStart, mentionStart]);

  function applyMention(start: number, end: number, label: string, prefixSpace = false) {
    const beforeHead = text.slice(0, start);
    const after = text.slice(end);
    const suffix = after.startsWith(" ") ? after.slice(1) : after;
    const token = `${prefixSpace ? " " : ""}@${label} `;
    const next = beforeHead + token + suffix;
    const nextPos = beforeHead.length + token.length;
    pendingCursor.current = nextPos;
    onEdit(next);
    setCursor(nextPos);
    setSuggestIdx(0);
    setDismissedStart(null);
  }

  function insertAutocompleteMention(label: string) {
    if (!mention) return;
    applyMention(mention.start, mention.end, label);
  }

  function insertChipMention(label: string) {
    const el = inputRef.current;
    const pos =
      el && document.activeElement === el
        ? (el.selectionStart ?? cursor)
        : Math.min(cursor, text.length);
    const active = matchMention(text, pos);
    if (active) {
      applyMention(active.start, active.end, label);
      return;
    }
    const before = text.slice(0, pos);
    const needSpace = before.length > 0 && !/\s$/.test(before);
    applyMention(pos, pos, label, needSpace);
  }

  function resetMentions() {
    setCursor(0);
    setSuggestIdx(0);
    setDismissedStart(null);
  }

  function handleMentionKeyDown(e: KeyboardEvent<HTMLTextAreaElement>): boolean {
    if (!suggestOpen || !mention || e.nativeEvent.isComposing) return false;
    if (e.key === "ArrowDown") {
      e.preventDefault();
      setSuggestIdx((activeSuggestIdx + 1) % suggestMatches.length);
      return true;
    }
    if (e.key === "ArrowUp") {
      e.preventDefault();
      setSuggestIdx((activeSuggestIdx - 1 + suggestMatches.length) % suggestMatches.length);
      return true;
    }
    if ((e.key === "Enter" && !e.shiftKey) || e.key === "Tab") {
      e.preventDefault();
      insertAutocompleteMention(suggestMatches[activeSuggestIdx].label);
      return true;
    }
    if (e.key === "Escape") {
      e.preventDefault();
      setDismissedStart(mention.start);
      return true;
    }
    return false;
  }

  return {
    suggestOpen,
    suggestMatches,
    activeSuggestIdx,
    setCursor,
    setSuggestIdx,
    insertAutocompleteMention,
    insertChipMention,
    resetMentions,
    handleMentionKeyDown,
  };
}
