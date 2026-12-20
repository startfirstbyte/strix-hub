import { call, enc } from "./client.ts";
import type { ActivityStep } from "./members.ts";
import type { Provider } from "./providers.ts";

export interface Handoff {
  id: number;
  from: string | null;
  to_role: string;
  brief: string;
  status: "proposed" | "approved" | "declined";
}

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

export interface TaskView {
  id: number;
  member_id: number;
  provider: Provider;
  label: string;
  title: string;
  brief: string;
  state: TaskState;
  waiting_for: string | null;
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

export const tasksApi = {
  decideHandoff: (id: number, approve: boolean) => call("POST", `/handoffs/${id}`, { approve }),
  tasks: (code: string) => call<PlanView[]>("GET", `/rooms/${enc(code)}/tasks`),
  taskAction: (taskId: number, action: "retry" | "cancel" | "done") =>
    call<void>("POST", `/tasks/${taskId}`, { action }),
};
