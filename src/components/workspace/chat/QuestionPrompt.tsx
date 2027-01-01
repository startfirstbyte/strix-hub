import { Fragment, useEffect, useEffectEvent, useImperativeHandle, useMemo, useRef, useState, type KeyboardEvent, type Ref } from "react";
import { Icon, ProviderBadge } from "../../../lib/icons";
import { parseQuestion } from "../../../lib/questionOptions.ts";
import { splitStatus, type FileRef } from "../../../lib/reply";
import { OpenFileContext } from "../markdown/inline";
import { blocks } from "../MessageMarkdown";
import { messageTokens } from "../messageView";
import { providerMeta } from "../task/providerMeta";
import type { PendingQuestion } from "./useQuestions";

export interface QuestionPromptHandle {
  /** Shows that question and moves focus to its answer controls. */
  show: (key: string) => void;
}

/** The answer being given to one question. */
interface Draft {
  choice: number | null;
  text: string;
  sending: boolean;
  error: string | null;
}

const EMPTY_DRAFT: Draft = { choice: null, text: "", sending: false, error: null };

interface FocusRequest {
  to: "answer" | "panel";
  /** The task to fall back to when no question is left to focus. */
  taskId: number | null;
}

/** The Markdown to show and the choices of a question, parsed once per question rather than per key press. */
function useParsedQuestion(text: string) {
  return useMemo(() => {
    const { body, options } = parseQuestion(splitStatus(text).rest);
    return { tokens: messageTokens(body), options };
  }, [text]);
}

/** The choice that a lone choice number, typed as the answer, stands for. */
function numberedChoice(typed: string, count: number): number | null {
  const choice = Number(typed) - 1;
  return /^[1-9]$/.test(typed) && choice < count ? choice : null;
}

/** The choice an answer stands for, if any, and the text that will be sent. */
function givenAnswer(draft: Draft, options: readonly { label: string }[]) {
  const typed = draft.text.trim();
  const selected = draft.choice ?? numberedChoice(typed, options.length);
  return { selected, answer: selected === null ? typed : options[selected]?.label ?? "" };
}

/** Keys the panel leaves alone: composing, shortcuts, and those of a dialog opened from the question, such as an enlarged table. */
function isOtherKey(e: KeyboardEvent<HTMLElement>, target: HTMLElement): boolean {
  return e.nativeEvent.isComposing || e.ctrlKey || e.metaKey || e.altKey || !!target.closest("dialog");
}

/** Enter sends from the answer field and from the selected choice; everywhere else it does what the focused control does. */
function enterSends(target: HTMLElement): boolean {
  return target.classList.contains("qp-input") || target.getAttribute("aria-checked") === "true";
}

/** The typed answer with Send, the last send failure and the keys the panel takes. */
function AnswerFoot({ draft, choiceCount, canSend, onType, onSend }: {
  draft: Draft;
  choiceCount: number;
  canSend: boolean;
  onType: (text: string) => void;
  onSend: () => void;
}) {
  const inputLabel = choiceCount ? "Type another answer" : "Type your answer";
  const keyCount = Math.min(choiceCount, 9);
  return (
    <div className="qp-foot">
      {draft.error && (
        <div className="qp-error" role="alert">
          {Icon.warning(14)}
          <span>Could not send answer: {draft.error}. Your answer is kept.</span>
        </div>
      )}
      <div className="qp-input-row">
        <input type="text" className={draft.error ? "qp-input is-err" : "qp-input"} value={draft.text}
          placeholder={`${inputLabel}…`} aria-label={inputLabel} aria-invalid={!!draft.error}
          disabled={draft.sending}
          onChange={(e) => onType(e.target.value)} />
        <button type="button" className="pri qp-send" disabled={draft.sending || !canSend}
          onClick={onSend}>
          {draft.sending ? (
            <>
              <span className="qp-spin" aria-hidden="true">{Icon.spinner(14)}</span>
              Sending…
            </>
          ) : "Send"}
        </button>
      </div>
      <div className="qp-keys">
        {keyCount > 0 && (
          <span>
            <kbd>1</kbd>{keyCount > 1 && <>–<kbd>{keyCount}</kbd></>} pick a choice
          </span>
        )}
        <span><kbd>Enter</kbd> send</span>
        <span><kbd>Esc</kbd> dismiss</span>
      </div>
    </div>
  );
}

function answerControl(section: HTMLElement): HTMLElement | null {
  const input = section.querySelector<HTMLInputElement>(".qp-input");
  return section.querySelector<HTMLElement>('[role="radio"][aria-checked="true"]')
    ?? (input?.value ? input : section.querySelector<HTMLElement>('[role="radio"]') ?? input);
}

/**
 * The questions of the tasks that wait for the user, one at a time, above the message box. Keys are
 * handled only for events inside the panel, and it never takes focus by appearing.
 */
export default function QuestionPrompt({ ref, questions, onSend, onDismiss, onFocusLeft, onOpenPath }: {
  ref?: Ref<QuestionPromptHandle>;
  questions: readonly PendingQuestion[];
  /** Resolves once the answer is posted. */
  onSend: (question: PendingQuestion, answer: string) => Promise<void>;
  onDismiss: (question: PendingQuestion) => void;
  /** Focus was in the panel and no question is left: `taskId` is the dismissed one. */
  onFocusLeft: (taskId: number | null) => void;
  onOpenPath: (file: FileRef) => void;
}) {
  const [currentKey, setCurrentKey] = useState<string | null>(null);
  const [drafts, setDrafts] = useState<ReadonlyMap<string, Draft>>(new Map());
  const [focusRequest, setFocusRequest] = useState<FocusRequest | null>(null);
  const sectionRef = useRef<HTMLElement>(null);
  const inFlight = useRef(new Set<string>());

  const index = Math.max(0, questions.findIndex((q) => q.key === currentKey));
  const question = questions.at(index);
  // Stay on the question shown, even when another one appears before it.
  if (question && question.key !== currentKey) setCurrentKey(question.key);

  const { tokens, options } = useParsedQuestion(question?.text ?? "");

  useImperativeHandle(ref, () => ({
    show(key) {
      setCurrentKey(key);
      setFocusRequest({ to: "answer", taskId: null });
    },
  }), []);

  const placeFocus = useEffectEvent((request: FocusRequest) => {
    const section = sectionRef.current;
    if (!section) onFocusLeft(request.taskId);
    else if (request.to === "answer") answerControl(section)?.focus();
    else section.focus();
  });
  useEffect(() => {
    if (focusRequest) placeFocus(focusRequest);
  }, [focusRequest]);

  if (!question) return null;
  const { key, task, member } = question;
  const draft = drafts.get(key) ?? EMPTY_DRAFT;
  const { selected, answer } = givenAnswer(draft, options);
  const provider = providerMeta(task.provider, member);

  function update(questionKey: string, change: Partial<Draft>) {
    setDrafts((current) => new Map(current).set(questionKey, { ...(current.get(questionKey) ?? EMPTY_DRAFT), ...change }));
  }

  function pick(choice: number) {
    update(key, { choice, text: "", error: null });
  }

  const hasFocus = () => !!sectionRef.current?.contains(document.activeElement ?? null);
  /** Disabling the controls drops focus to the page; anywhere else means the user moved on. */
  const focusWasKept = () => !document.activeElement || document.activeElement === document.body || hasFocus();

  async function send(asked: PendingQuestion) {
    if (!answer || draft.sending || inFlight.current.has(asked.key)) return;
    const focused = hasFocus();
    inFlight.current.add(asked.key);
    update(asked.key, { sending: true, error: null });
    try {
      await onSend(asked, answer);
      setDrafts((current) => {
        const next = new Map(current);
        next.delete(asked.key);
        return next;
      });
      if (focused && focusWasKept()) setFocusRequest({ to: "panel", taskId: null });
    } catch (e) {
      update(asked.key, { sending: false, error: String(e) });
      if (focused && focusWasKept()) setFocusRequest({ to: "answer", taskId: null });
    } finally {
      inFlight.current.delete(asked.key);
    }
  }

  function dismiss(asked: PendingQuestion) {
    if (draft.sending) return;
    const focused = hasFocus();
    onDismiss(asked);
    if (focused) setFocusRequest({ to: "panel", taskId: asked.task.id });
  }

  function page(step: number) {
    const next = questions.at(index + step);
    if (index + step >= 0 && next) setCurrentKey(next.key);
  }

  function handleKey(e: KeyboardEvent<HTMLElement>, asked: PendingQuestion) {
    const target = e.target as HTMLElement;
    if (isOtherKey(e, target)) return;
    if (e.key === "Escape") {
      e.preventDefault();
      e.stopPropagation();
      dismiss(asked);
    } else if (e.key === "Enter") {
      if (!enterSends(target) || e.shiftKey) return;
      e.preventDefault();
      // A held key that just selected a choice must not go on to send it.
      if (!e.repeat) void send(asked);
    } else if (/^[1-9]$/.test(e.key) && !target.matches("input, textarea") && !draft.sending) {
      const choice = Number(e.key) - 1;
      if (choice >= options.length) return;
      e.preventDefault();
      pick(choice);
      sectionRef.current?.querySelectorAll<HTMLElement>('[role="radio"]')[choice]?.focus();
    }
  }

  return (
    <section className="qp" ref={sectionRef} tabIndex={-1} aria-busy={draft.sending}
      aria-label={`Question from ${provider.name} for task #${task.id}`}
      onKeyDown={(e) => handleKey(e, question)}>
      <div className="qp-head">
        <span className={`qp-who ${provider.colorClass}`}>
          <ProviderBadge name={member.app} />
          {provider.name} · {task.label}
        </span>
        <span className="qp-sep" aria-hidden="true">·</span>
        <span className="qp-task" title={task.title}>#{task.id}: {task.title}</span>
        <div className="qp-head-end">
          {questions.length > 1 && (
            // aria-disabled keeps focus on the button when the last page is reached.
            <div className="qp-pager" role="group" aria-label="Waiting tasks">
              <button type="button" className="btn icon-btn-sm" aria-label="Previous waiting task"
                aria-disabled={index === 0} disabled={draft.sending} onClick={() => page(-1)}>
                {Icon.chevronLeft(14)}
              </button>
              <span className="qp-pager-count" aria-live="polite">{index + 1} of {questions.length}</span>
              <button type="button" className="btn icon-btn-sm" aria-label="Next waiting task"
                aria-disabled={index === questions.length - 1} disabled={draft.sending} onClick={() => page(1)}>
                {Icon.chevronRight(14)}
              </button>
            </div>
          )}
          <button type="button" className="btn icon-btn-sm qp-close" aria-label="Dismiss question" title="Dismiss (Esc)"
            disabled={draft.sending} onClick={() => dismiss(question)}>
            {Icon.x(14)}
          </button>
        </div>
      </div>

      {/* Remounted per question, so scroll position and focus never carry over to another one. */}
      <Fragment key={key}>
        {tokens.length > 0 && (
          <div className="qp-body" role="region" aria-label="Question text" tabIndex={0}>
            <OpenFileContext.Provider value={onOpenPath}>
              <div className="md-reply">{blocks(tokens)}</div>
            </OpenFileContext.Provider>
          </div>
        )}

        {options.length > 0 && (
          <div className="qp-choices" role="radiogroup" aria-label="Choices">
            {options.map((option, i) => (
              // rules-check: allow ts-12-index-key rows of one parsed table never move
              <button key={i} type="button" className="qp-choice" role="radio" aria-checked={selected === i}
                disabled={draft.sending} onClick={() => pick(i)}>
                <span className="qp-key">{i + 1}</span>
                <span className="qp-choice-text">
                  <span className="qp-choice-label">{option.label}</span>
                  {option.impact && <span className="qp-choice-impact">{option.impact}</span>}
                </span>
                {option.recommended && <span className="qp-rec">Recommended</span>}
              </button>
            ))}
          </div>
        )}

        <AnswerFoot draft={draft} choiceCount={options.length} canSend={!!answer}
          onType={(value) => update(key, { text: value, choice: value.trim() ? null : draft.choice, error: null })}
          onSend={() => void send(question)} />
      </Fragment>
    </section>
  );
}
