import type { TaskView } from "../../../lib/api";
import { retryTime } from "../../../lib/api/format.ts";

/** Where a waiting task can take the reader. */
export interface BlockerLinks {
  onOpenTask: (taskId: number) => void;
  onOpenApproval: (requestId: number) => void;
}

/** What holds the task, who must act, and when Strix tries again. */
export default function TaskBlocker({ task, assignee, onOpenTask, onOpenApproval }: BlockerLinks & {
  task: TaskView;
  assignee: string;
}) {
  const wait = task.wait;
  if (!wait) return null;
  switch (wait.kind) {
    case "dependencies":
      return (
        <div className="small muted">
          Starts when these tasks are done:
          <ul className="task-blockers">
            {wait.tasks.map((blocking) => (
              <li key={blocking.id}>
                <button type="button" className="task-link" onClick={() => onOpenTask(blocking.id)}>
                  #{blocking.id} {blocking.label}: {blocking.title}
                </button>
              </li>
            ))}
          </ul>
        </div>
      );
    case "approval":
      return (
        <div className="small">
          You need to approve a request.{" "}
          <button type="button" className="task-link" onClick={() => onOpenApproval(wait.request_id)}>
            Open approval request
          </button>
        </div>
      );
    case "user":
      return (
        <div className="small">
          <b>You need to answer.</b> {wait.question}
        </div>
      );
    case "provider":
      return (
        <div className="small muted">
          <b>{task.waiting_for ?? "Another agent"} needs to answer.</b> {wait.question}
          {wait.retry_at !== null && <div>It is out of quota. Strix retries {retryTime(wait.retry_at)}.</div>}
        </div>
      );
    case "quota":
      return (
        <div className="small muted">
          {assignee} reached its usage limit.{" "}
          {wait.retry_at === null
            ? "The reset time is unknown. Resume or restart the agent."
            : `Strix retries ${retryTime(wait.retry_at)}.`}
        </div>
      );
    case "retry":
      return <div className="small muted">The last turn failed. Strix retries {retryTime(wait.retry_at)}.</div>;
    default: {
      const unhandled: never = wait;
      return unhandled;
    }
  }
}
