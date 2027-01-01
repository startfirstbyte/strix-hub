// What a task row derives from its task, without runtime imports.
import type { Member, TaskState, TaskView } from "../../../lib/api";

/** Stopped until someone acts: the row offers a retry and shows its note as an error. */
export const isStuck = (state: TaskState) => state === "failed" || state === "blocked";

/** The note repeats a question, which the blocker line or the question panel already shows. */
export const noteIsQuestion = ({ wait }: TaskView) =>
  wait?.kind === "user" || (wait?.kind === "provider" && wait.question !== null);

/** The steps and tools of a task: the live ones of its agent while it runs, else those the task keeps. */
export function taskProgress(task: TaskView, member: Member | undefined) {
  const live = task.state === "running" ? member?.activity ?? null : null;
  const steps = live ? live.steps : task.steps;
  const tools = live ? live.recent : task.tools;
  const currentTool = live?.current ?? null;
  return {
    steps,
    tools,
    currentTool,
    hasSteps: steps.length > 0,
    hasTools: tools.length > 0 || currentTool !== null,
  };
}
