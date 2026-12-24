import { call, enc } from "./client.ts";
import type { ActivityStep } from "./members.ts";
import type { Provider } from "./providers.ts";

export type TaskState =
  | "waiting_dep"
  | "queued"
  | "running"
  | "needs_user"
  | "waiting_provider"
  | "done"
  | "blocked"
  | "failed"
  | "cancelled";

export interface BlockingTask {
  id: number;
  label: string;
  title: string;
}

/** Why a task is not progressing. Times are Unix seconds. */
export type TaskWait =
  | { kind: "dependencies"; tasks: BlockingTask[] }
  | { kind: "approval"; request_id: number }
  | { kind: "user"; question: string | null }
  | { kind: "provider"; question: string | null; retry_at: number | null }
  | { kind: "quota"; retry_at: number | null }
  | { kind: "retry"; retry_at: number };

export interface TaskView {
  id: number;
  member_id: number;
  provider: Provider;
  label: string;
  title: string;
  brief: string;
  state: TaskState;
  waiting_for: string | null;
  wait: TaskWait | null;
  /** The review is stuck and the user may ask for another one. */
  can_request_review: boolean;
  note: string | null;
  run_seconds: number;
  tool_count: number;
  steps: ActivityStep[];
  tools: { tool: string; detail: string; title?: string | null; seconds: number }[];
}

export interface PlanView {
  id: number;
  message_id: number | null;
  created_at: number;
  tasks: TaskView[];
}

/** What the user can do with one task (`POST /tasks/{id}`). */
export type TaskAction = "retry" | "cancel" | "done" | "review";

export const tasksApi = {
  tasks: (code: string) => call<PlanView[]>("GET", `/rooms/${enc(code)}/tasks`),
  taskAction: (taskId: number, action: TaskAction) =>
    call<void>("POST", `/tasks/${taskId}`, { action }),
};
