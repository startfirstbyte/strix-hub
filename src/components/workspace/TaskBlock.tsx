import { useMemo } from "react";
import type { Attachment, Member, Message, PlanView } from "../../lib/api";
import type { FileRef } from "../../lib/reply";
import { groupTaskMessages } from "./task/taskMessages";
import TaskRow from "./task/TaskRow";

export interface TaskBlockProps {
  plan: PlanView;
  members: Member[];
  messages: Message[];
  compact?: boolean;
  onAction: (taskId: number, action: "retry" | "cancel" | "done") => Promise<void>;
  onOpenFile: (a: Attachment) => void;
  onOpenPath: (f: FileRef) => void;
  onOpenCanvas?: () => void;
}

export function TaskBlock({
  plan,
  members,
  messages,
  compact,
  onAction,
  onOpenFile,
  onOpenPath,
  onOpenCanvas,
}: TaskBlockProps) {
  const byTaskId = useMemo(() => groupTaskMessages(messages), [messages]);
  if (!plan.tasks.length) return null;
  const byMemberId = new Map(members.map((m) => [m.id, m]));

  return (
    <div className="tasks" role="group" aria-label="Tasks">
      {plan.tasks.map((task) => (
        <TaskRow
          key={task.id}
          task={task}
          member={byMemberId.get(task.member_id)}
          members={members}
          messages={byTaskId.get(task.id)}
          compact={compact}
          onAction={onAction}
          onOpenFile={onOpenFile}
          onOpenPath={onOpenPath}
          onOpenCanvas={onOpenCanvas}
        />
      ))}
    </div>
  );
}

export default TaskBlock;
