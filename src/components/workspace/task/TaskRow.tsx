import { useState, type ReactNode } from "react";
import type { ActivityStep, Attachment, Member, TaskAction, TaskView } from "../../../lib/api";
import type { FileRef } from "../../../lib/reply";
import { Icon } from "../../../lib/icons";
import { groupRuns } from "../../../lib/activity";
import { ToolText } from "../ToolText";
import { providerMeta } from "./providerMeta";
import TaskBlocker, { type BlockerLinks } from "./TaskBlocker";
import TaskFile, { stopSummaryKey } from "./TaskFile";
import { duration } from "../../../lib/duration.ts";
import Elapsed from "../Elapsed";
import { taskStatus } from "./taskStatus";
import TaskTalk from "./TaskTalk";
import type { TaskMessages } from "./taskMessages";

const EMPTY_MESSAGES: TaskMessages = { chat: [], attachments: [] };

const STEP_ICON: Record<ActivityStep["status"], () => ReactNode> = {
  pending: () => Icon.dashCircle(15),
  in_progress: () => Icon.spinner(15),
  done: () => Icon.check(15),
};

const STEP_CLASS: Record<ActivityStep["status"], string> = {
  pending: "st-wait",
  in_progress: "st-run",
  done: "st-done",
};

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
  const [busy, setBusy] = useState(false);
  const [actionError, setActionError] = useState<string | null>(null);
  // A room keeps all its tasks on screen, so only an opened one builds its details.
  const [open, setOpen] = useState(false);

  const prov = providerMeta(task.provider, member);
  const { chat: taskMessages, attachments: taskAttachments } = messages;

  async function run(action: TaskAction) {
    setBusy(true);
    setActionError(null);
    try {
      await onAction(task.id, action);
    } catch (e) {
      setActionError(String(e));
    } finally {
      setBusy(false);
    }
  }

  const state: string = task.state;
  const isErrorState = state === "failed" || state === "blocked";
  const isMutedTitle = state === "waiting_dep" || state === "cancelled";
  const isTerminal = state === "done" || state === "cancelled";

  const { statusIcon, statusIconClass, statusClass, statusContent } = taskStatus(task, member, { onOpenTask, onOpenApproval, onShowQuestion });
  const fileChips = state === "done" && taskAttachments.map((file) => (
    <TaskFile key={file.id} summary file={file} onOpenFile={onOpenFile} />
  ));

  const quickRetry = isErrorState && (
    <button
      type="button"
      className="task-retry"
      disabled={busy}
      onClick={(e) => {
        e.preventDefault();
        e.stopPropagation();
        void run("retry");
      }}
      onKeyDown={stopSummaryKey}
      onKeyUp={stopSummaryKey}
    >
      {Icon.refresh(13)}
      Retry
    </button>
  );

  const live = state === "running" ? member?.activity ?? null : null;
  const steps = live ? live.steps : task.steps;
  const tools = live ? live.recent : task.tools;
  const currentTool = live?.current ?? null;
  const hasSteps = steps.length > 0;
  const hasTools = tools.length > 0 || currentTool !== null;
  // The blocker line or the question panel already shows the note of a question.
  const noteIsQuestion = task.wait?.kind === "user" || (task.wait?.kind === "provider" && task.wait.question !== null);
  const showDoneToolSummary =
    state === "done" && !hasSteps && !hasTools && taskMessages.length === 0 && (!task.note || task.tool_count > 0);

  return (
    <details className={compact ? "task task-narrow" : "task"} data-task-id={task.id}
      onToggle={(e) => setOpen(e.currentTarget.open)}>
      <summary>
        <span className={`st ${statusIconClass}`}>{statusIcon}</span>
        {compact ? (
          <>
            <span className="task-l1">
              <span className={`tag ${prov.colorClass}`}>{prov.name} · {task.label}</span>
              <span className={statusClass}>{statusContent}</span>
            </span>
            <span className={`task-l2${isMutedTitle ? " muted" : ""}`}>
              <span className="cut">{task.title}</span>
              {fileChips}
              {quickRetry}
            </span>
          </>
        ) : (
          <>
            <span className={`tag ${prov.colorClass}`}>{prov.name} · {task.label}</span>
            <span className={`task-title${isMutedTitle ? " muted" : ""}`}>{task.title}</span>
            {fileChips}
            <span className={statusClass}>{statusContent}</span>
            {quickRetry}
          </>
        )}
        <span className="chev">{Icon.chevronDown(16)}</span>
      </summary>
      {open && (
        <div className="task-detail">
          {(hasSteps || hasTools) && (
            <div className={`task-cols${hasSteps && hasTools ? "" : " single"}`}>
              {hasSteps && (
                <div>
                  <h2>Steps</h2>
                  <ul className="task-steps">
                    {steps.map((s, i) => (
                      // rules-check: allow ts-12-index-key steps of one plan keep their order
                      <li key={i} className={s.status === "in_progress" ? "cur" : undefined}>
                        <span className={`st ${STEP_CLASS[s.status]}`}>{STEP_ICON[s.status]()}</span>
                        <span className="act-title">{s.title}</span>
                      </li>
                    ))}
                  </ul>
                </div>
              )}
              {hasTools && (
                <div>
                  <h2>Recent tools</h2>
                  <ul className="task-tools">
                    {groupRuns(tools).map((t, i) => (
                      // rules-check: allow ts-12-index-key finished tool runs are only appended
                      <li key={i}>
                        <b>{t.tool}</b>
                        <ToolText run={t} suffix={t.count > 1 ? ` ×${t.count}` : undefined} />
                        <span className="num">{t.seconds >= 1 ? duration(t.seconds) : ""}</span>
                      </li>
                    ))}
                    {currentTool && (
                      <li className="cur">
                        <b>{currentTool.tool}</b>
                        <ToolText run={currentTool} />
                        <Elapsed key={currentTool.started_at} since={currentTool.started_at} className="num" />
                      </li>
                    )}
                  </ul>
                </div>
              )}
            </div>
          )}
          <TaskBlocker task={task} assignee={member?.label ?? prov.name}
            onOpenTask={onOpenTask} onOpenApproval={onOpenApproval} onShowQuestion={onShowQuestion} />
          {task.note && !noteIsQuestion && <div className={isErrorState ? "small err" : "small muted"}>{task.note}</div>}
          {showDoneToolSummary && (
            <div className="small muted num">
              {task.tool_count} {task.tool_count === 1 ? "tool call" : "tool calls"}
            </div>
          )}
          {state === "cancelled" && !hasSteps && !hasTools && !task.note && taskMessages.length === 0 && (
            <div className="small muted">Cancelled.</div>
          )}
          <TaskTalk taskMessages={taskMessages} members={members} onOpenFile={onOpenFile}
            onOpenPath={onOpenPath} />
          {actionError && <div className="small err" role="alert">{actionError}</div>}
          {!isTerminal && (
            <div className="task-acts">
              {isErrorState && (
                <button type="button" className="pri" disabled={busy} onClick={() => void run("retry")}>
                  Retry
                </button>
              )}
              {task.can_request_review && (
                <button type="button" className="pri" disabled={busy} onClick={() => void run("review")}>
                  Request review
                </button>
              )}
              <button type="button" className="btn" disabled={busy} onClick={() => void run("done")}>
                Mark done
              </button>
              <button type="button" className="btn" disabled={busy} onClick={() => void run("cancel")}>
                Cancel
              </button>
            </div>
          )}
        </div>
      )}
    </details>
  );
}
