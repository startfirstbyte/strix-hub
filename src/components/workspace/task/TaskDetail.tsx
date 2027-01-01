import type { Attachment, Member, TaskAction, TaskView } from "../../../lib/api";
import type { FileRef } from "../../../lib/reply";
import TaskBlocker, { type BlockerLinks } from "./TaskBlocker";
import TaskProgress from "./TaskProgress";
import TaskTalk from "./TaskTalk";
import type { TaskMessages } from "./taskMessages";
import { isStuck, noteIsQuestion, taskProgress } from "./taskState";

/** The note of a task, and what to say when it left nothing else behind (`quiet`). */
function TaskNotes({ task, quiet }: { task: TaskView; quiet: boolean }) {
  return (
    <>
      {task.note && !noteIsQuestion(task) && <div className={isStuck(task.state) ? "small err" : "small muted"}>{task.note}</div>}
      {task.state === "done" && quiet && (!task.note || task.tool_count > 0) && (
        <div className="small muted num">
          {task.tool_count} {task.tool_count === 1 ? "tool call" : "tool calls"}
        </div>
      )}
      {task.state === "cancelled" && quiet && !task.note && <div className="small muted">Cancelled.</div>}
    </>
  );
}

/** What the user can do with a task that has not ended. */
function TaskActions({ task, busy, onRun }: { task: TaskView; busy: boolean; onRun: (action: TaskAction) => void }) {
  if (task.state === "done" || task.state === "cancelled") return null;
  return (
    <div className="task-acts">
      {isStuck(task.state) && (
        <button type="button" className="pri" disabled={busy} onClick={() => onRun("retry")}>
          Retry
        </button>
      )}
      {task.can_request_review && (
        <button type="button" className="pri" disabled={busy} onClick={() => onRun("review")}>
          Request review
        </button>
      )}
      <button type="button" className="btn" disabled={busy} onClick={() => onRun("done")}>
        Mark done
      </button>
      <button type="button" className="btn" disabled={busy} onClick={() => onRun("cancel")}>
        Cancel
      </button>
    </div>
  );
}

/** Everything below the summary of an opened task. */
export default function TaskDetail({
  task, member, providerName, members, messages, links, busy, actionError, onRun, onOpenFile, onOpenPath,
}: {
  task: TaskView;
  member: Member | undefined;
  /** Names the assignee when the member has left the room. */
  providerName: string;
  members: Member[];
  messages: TaskMessages;
  links: BlockerLinks;
  busy: boolean;
  actionError: string | null;
  onRun: (action: TaskAction) => void;
  onOpenFile: (a: Attachment) => void;
  onOpenPath: (f: FileRef) => void;
}) {
  const progress = taskProgress(task, member);
  const quiet = !progress.hasSteps && !progress.hasTools && messages.chat.length === 0;
  return (
    <div className="task-detail">
      <TaskProgress {...progress} />
      <TaskBlocker task={task} assignee={member?.label ?? providerName} {...links} />
      <TaskNotes task={task} quiet={quiet} />
      <TaskTalk taskMessages={messages.chat} members={members} onOpenFile={onOpenFile}
        onOpenPath={onOpenPath} />
      {actionError && <div className="small err" role="alert">{actionError}</div>}
      <TaskActions task={task} busy={busy} onRun={onRun} />
    </div>
  );
}
