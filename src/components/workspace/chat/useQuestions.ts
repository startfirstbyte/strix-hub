import { useState } from "react";
import type { Member, PlanView, TaskView } from "../../../lib/api";
import { mentionName } from "../../../lib/mention";

/** A task that waits for the user's answer. */
export interface PendingQuestion {
  /** Identifies one question, so a new question of the same task has a new key. */
  key: string;
  task: TaskView;
  member: Member;
  text: string;
}

/** The room message that answers, addressed to the member who asked. */
export function answerMessage(member: Member, answer: string): string {
  return `@${mentionName(member.label)} ${answer}`;
}

function pendingQuestions(plans: readonly PlanView[], members: readonly Member[]): PendingQuestion[] {
  const present = new Map(members.filter((m) => m.status !== "removed").map((m) => [m.id, m]));
  return plans.flatMap((plan) => plan.tasks).flatMap((task) => {
    const ask = task.wait?.kind === "user" ? task.wait.ask : null;
    const member = present.get(task.member_id);
    if (!ask || !member) return [];
    return [{ key: `${task.id}:${ask.message_id ?? ask.text}`, task, member, text: ask.text }];
  });
}

const storageKey = (code: string) => `strix:hidden-questions:${code}`;

/** Questions the user dismissed or answered in this room during this app session. */
function loadHidden(code: string): Set<string> {
  try {
    const stored: unknown = JSON.parse(sessionStorage.getItem(storageKey(code)) ?? "[]");
    return new Set(Array.isArray(stored) ? stored.filter((key) => typeof key === "string") : []);
  } catch {
    // Without storage, hidden questions last only while the room stays open.
    return new Set();
  }
}

function saveHidden(code: string, hidden: ReadonlySet<string>) {
  try {
    sessionStorage.setItem(storageKey(code), JSON.stringify([...hidden]));
  } catch {
    // See loadHidden.
  }
}

/** State here belongs to one room: the caller must remount it when `code` changes. */
export function useQuestions(code: string, plans: readonly PlanView[] | null, members: readonly Member[]) {
  const [hidden, setHidden] = useState<ReadonlySet<string>>(() => loadHidden(code));
  const all = pendingQuestions(plans ?? [], members);

  /** Also saves after the room was left, so an answer that arrives late stays hidden. */
  function change(update: (keys: Set<string>) => void) {
    const stored = loadHidden(code);
    update(stored);
    saveHidden(code, stored);
    setHidden((current) => {
      const next = new Set(current);
      update(next);
      return next;
    });
  }

  return {
    questions: all.filter((question) => !hidden.has(question.key)),
    hide: (key: string) => change((keys) => keys.add(key)),
    /** Brings the task's question back and returns its key. */
    unhide(taskId: number): string | undefined {
      const key = all.find((question) => question.task.id === taskId)?.key;
      if (key !== undefined) change((keys) => keys.delete(key));
      return key;
    },
  };
}
