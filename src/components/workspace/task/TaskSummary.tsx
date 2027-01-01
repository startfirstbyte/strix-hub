import type { Attachment, Member, TaskState, TaskView } from "../../../lib/api";
import { Icon } from "../../../lib/icons";
import type { providerMeta } from "./providerMeta";
import type { BlockerLinks } from "./TaskBlocker";
import TaskFile, { stopSummaryKey } from "./TaskFile";
import { isStuck } from "./taskState";
import { taskStatus } from "./taskStatus";

/** The files of a finished task. */
function DoneFiles({ state, files, onOpenFile }: {
  state: TaskState;
  files: Attachment[];
  onOpenFile: (file: Attachment) => void;
}) {
  if (state !== "done") return null;
  return files.map((file) => <TaskFile key={file.id} summary file={file} onOpenFile={onOpenFile} />);
}

/** Retry without opening the task. */
function QuickRetry({ state, busy, onRetry }: { state: TaskState; busy: boolean; onRetry: () => void }) {
  if (!isStuck(state)) return null;
  return (
    <button
      type="button"
      className="task-retry"
      disabled={busy}
      onClick={(e) => {
        e.preventDefault();
        e.stopPropagation();
        onRetry();
      }}
      onKeyDown={stopSummaryKey}
      onKeyUp={stopSummaryKey}
    >
      {Icon.refresh(13)}
      Retry
    </button>
  );
}

/** The one line of a closed task, or two when the row is narrow. */
export default function TaskSummary({ task, member, provider, compact, files, busy, links, onRetry, onOpenFile }: {
  task: TaskView;
  member: Member | undefined;
  provider: ReturnType<typeof providerMeta>;
  compact?: boolean;
  files: Attachment[];
  busy: boolean;
  links: BlockerLinks;
  onRetry: () => void;
  onOpenFile: (file: Attachment) => void;
}) {
  const { statusIcon, statusIconClass, statusClass, statusContent } = taskStatus(task, member, links);
  const isMutedTitle = task.state === "waiting_dep" || task.state === "cancelled";
  const tag = <span className={`tag ${provider.colorClass}`}>{provider.name} · {task.label}</span>;
  const status = <span className={statusClass}>{statusContent}</span>;
  const fileChips = <DoneFiles state={task.state} files={files} onOpenFile={onOpenFile} />;
  const quickRetry = <QuickRetry state={task.state} busy={busy} onRetry={onRetry} />;

  return (
    <summary>
      <span className={`st ${statusIconClass}`}>{statusIcon}</span>
      {compact ? (
        <>
          <span className="task-l1">
            {tag}
            {status}
          </span>
          <span className={`task-l2${isMutedTitle ? " muted" : ""}`}>
            <span className="cut">{task.title}</span>
            {fileChips}
            {quickRetry}
          </span>
        </>
      ) : (
        <>
          {tag}
          <span className={`task-title${isMutedTitle ? " muted" : ""}`}>{task.title}</span>
          {fileChips}
          {status}
          {quickRetry}
        </>
      )}
      <span className="chev">{Icon.chevronDown(16)}</span>
    </summary>
  );
}
