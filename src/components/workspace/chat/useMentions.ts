import { useEffect, useLayoutEffect, useRef, useState, type KeyboardEvent, type RefObject } from "react";
import type { Member, ProjectFile } from "../../../lib/api";
import { mentionName } from "../../../lib/mention";
import { useProjectFiles } from "./ProjectPicker";

/** Find the `@query` token right in front of the pointer (at the beginning of the line or behind the white space). */
function matchMention(value: string, pos: number): { start: number; end: number; query: string } | null {
  const clamped = Math.max(0, Math.min(pos, value.length));
  const before = value.slice(0, clamped);
  const m = /(?:^|\s)@([^\s]*)$/.exec(before);
  if (!m) return null;
  const start = m.index + (m[0].startsWith("@") ? 0 : 1);
  return { start, end: clamped, query: m[1] };
}

/** The first project files the query finds. Nothing is searched while it is empty or not `enabled`. */
function useFileMatches(code: string, query: string, enabled: boolean): ProjectFile[] {
  const lookup = useProjectFiles(code, "", query, false, enabled && !!query);
  return lookup?.data?.entries.filter(file => !file.dir).slice(0, 5) ?? [];
}

export function useMentions({
  code,
  hasFolder,
  onFile,
  onBrowse,
  text,
  providers,
  inputRef,
  onEdit,
}: {
  code: string;
  hasFolder?: boolean;
  onFile: (file: ProjectFile) => void;
  onBrowse: () => void;
  text: string;
  providers: Member[];
  inputRef: RefObject<HTMLTextAreaElement | null>;
  onEdit: (value: string) => void;
}) {
  const [cursor, setCursor] = useState(0);
  const [suggestIdx, setSuggestIdx] = useState(0);
  const [dismissedStart, setDismissedStart] = useState<number | null>(null);
  const pendingCursor = useRef<number | null>(null);

  const mention = matchMention(text, cursor);
  const isDismissed = mention !== null && dismissedStart === mention.start;
  const showProjectFiles = hasFolder === true && !!mention && !isDismissed;
  const fileMatches = useFileMatches(code, mention?.query ?? "", showProjectFiles);
  const suggestMatches = mention
    // A query has no spaces, so the name without them covers the label's own prefix too.
    ? providers.filter(member => mentionName(member.label).toLowerCase().startsWith(mention.query.toLowerCase()))
    : [];
  const count = suggestMatches.length + fileMatches.length + Number(showProjectFiles);
  const suggestOpen = !!mention && !isDismissed && count > 0;
  const activeSuggestIdx = Math.min(suggestIdx, Math.max(count - 1, 0));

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
    const name = mentionName(label);
    const el = inputRef.current;
    const pos =
      el && document.activeElement === el
        ? (el.selectionStart ?? cursor)
        : Math.min(cursor, text.length);
    const active = matchMention(text, pos);
    if (active) {
      applyMention(active.start, active.end, name);
      return;
    }
    const before = text.slice(0, pos);
    const needSpace = before.length > 0 && !/\s$/.test(before);
    applyMention(pos, pos, name, needSpace);
  }

  function resetMentions() {
    setCursor(0);
    setSuggestIdx(0);
    setDismissedStart(null);
  }

  function selectSuggestion(index: number) {
    const provider = suggestMatches[index];
    if (provider) {
      insertAutocompleteMention(mentionName(provider.label));
      return;
    }
    const file = fileMatches[index - suggestMatches.length];
    if (file) onFile(file);
    else if (showProjectFiles) onBrowse();
  }

  function dismissMention() {
    setDismissedStart(mention?.start ?? null);
  }

  function handleMentionKeyDown(e: KeyboardEvent<HTMLTextAreaElement>): boolean {
    if (!suggestOpen || !mention || e.nativeEvent.isComposing) return false;
    if (e.key === "ArrowDown") {
      e.preventDefault();
      setSuggestIdx((activeSuggestIdx + 1) % count);
      return true;
    }
    if (e.key === "ArrowUp") {
      e.preventDefault();
      setSuggestIdx((activeSuggestIdx - 1 + count) % count);
      return true;
    }
    if ((e.key === "Enter" && !e.shiftKey) || e.key === "Tab") {
      e.preventDefault();
      selectSuggestion(activeSuggestIdx);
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
    fileMatches,
    showProjectFiles,
    selectSuggestion,
    dismissMention,
    activeSuggestIdx,
    setCursor,
    setSuggestIdx,
    insertAutocompleteMention,
    insertChipMention,
    resetMentions,
    handleMentionKeyDown,
  };
}
