import { useState } from "react";
import type { Attachment, Member, TaskAction, TaskView } from "../../../lib/api";
import type { FileRef } from "../../../lib/reply";
import { providerMeta } from "./providerMeta";
import type { BlockerLinks } from "./TaskBlocker";
import TaskDetail from "./TaskDetail";
import TaskSummary from "./TaskSummary";
import type { TaskMessages } from "./taskMessages";
import { useTaskAction } from "./useTaskAction";

const EMPTY_MESSAGES: TaskMessages = { chat: [], attachments: [] };

export default function TaskRow({
  task,
  member,
  members,
  messages = EMPTY_MESSAGES,
  compact,
  onAction,
  onOpenFile,
  onOpenPath,
  onOpenTask,
  onOpenApproval,
  onShowQuestion,
}: BlockerLinks & {
  task: TaskView;
  member?: Member;
  members: Member[];
  messages?: TaskMessages;
  compact?: boolean;
  onAction: (taskId: number, action: TaskAction) => Promise<void>;
  onOpenFile: (a: Attachment) => void;
  onOpenPath: (f: FileRef) => void;
}) {
  const { busy, actionError, run } = useTaskAction(task.id, onAction);
  // A room keeps all its tasks on screen, so only an opened one builds its details.
  const [open, setOpen] = useState(false);

  const provider = providerMeta(task.provider, member);
  const links = { onOpenTask, onOpenApproval, onShowQuestion };

  return (
    <details className={compact ? "task task-narrow" : "task"} data-task-id={task.id}
      onToggle={(e) => setOpen(e.currentTarget.open)}>
      <TaskSummary task={task} member={member} provider={provider} compact={compact} files={messages.attachments}
        busy={busy} links={links} onRetry={() => void run("retry")} onOpenFile={onOpenFile} />
      {open && (
        <TaskDetail task={task} member={member} providerName={provider.name} members={members} messages={messages}
          links={links} busy={busy} actionError={actionError} onRun={(action) => void run(action)}
          onOpenFile={onOpenFile} onOpenPath={onOpenPath} />
      )}
    </details>
  );
}
