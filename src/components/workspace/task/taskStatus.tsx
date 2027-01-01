import { Fragment, type ReactNode } from "react";
import type { Member, TaskView } from "../../../lib/api";
import { Icon } from "../../../lib/icons";
import { ToolText } from "../ToolText";
import { retryTime } from "../../../lib/api/format.ts";
import { duration } from "../../../lib/duration.ts";
import Elapsed from "../Elapsed";
import SummaryLink from "./SummaryLink";
import type { BlockerLinks } from "./TaskBlocker";

/** "Queued", or what holds a task that is ready to run. */
function queuedStatus({ wait }: TaskView): string {
  if (wait?.kind === "quota") {
    return wait.retry_at === null ? "Waiting for quota" : `Waiting for quota · retries ${retryTime(wait.retry_at)}`;
  }
  return wait?.kind === "retry" ? `Retries ${retryTime(wait.retry_at)}` : "Queued";
}

function dependencyStatus(task: TaskView, onOpenTask: (taskId: number) => void): ReactNode {
  if (task.wait?.kind !== "dependencies") return "Waiting";
  // One element, so the flex gap of the status does not spread the sentence.
  return (
    <span>
      Waiting for{" "}
      {task.wait.tasks.map((blocking, i) => (
        <Fragment key={blocking.id}>
          {i > 0 && ", "}
          <SummaryLink onClick={() => onOpenTask(blocking.id)}>{blocking.label.toLowerCase()}</SummaryLink>
        </Fragment>
      ))}
    </span>
  );
}

function needsUserStatus({ wait }: TaskView, onOpenApproval: (requestId: number) => void): ReactNode {
  if (wait?.kind === "user") return "Waiting for you";
  if (wait?.kind !== "approval") return "Waiting for your OK";
  return <SummaryLink onClick={() => onOpenApproval(wait.request_id)}>Waiting for your OK</SummaryLink>;
}

function providerStatus({ wait, waiting_for }: TaskView): string {
  const status = `Waiting for ${waiting_for ?? "provider"}`;
  if (wait?.kind !== "provider" || wait.retry_at === null) return status;
  return `${status} · retries ${retryTime(wait.retry_at)}`;
}

/** The tool the agent runs, that it is thinking, or only "Running" when the Hub sends no activity. */
function runningStatus(member: Member | undefined): ReactNode {
  const act = member?.activity;
  if (!act) return "Running";
  const cur = act.current;
  const since = cur?.started_at ?? act.started_at;
  const clock = since !== undefined && <Elapsed key={since} since={since} />;
  if (!cur) {
    return (
      <>
        <span>Thinking…</span>
        {clock}
      </>
    );
  }
  return (
    <>
      <span>Running {cur.tool}</span>
      {(cur.detail || cur.title) && <ToolText run={cur} />}
      {clock}
    </>
  );
}

export function taskStatus(task: TaskView, member: Member | undefined, links: BlockerLinks) {
  let statusIcon: ReactNode;
  let statusIconClass: string;
  let statusClass = "task-status";
  let statusContent: ReactNode;

  // Older tasks may report "todo" instead of "queued".
  const state: string = task.state;
  switch (state) {
    case "done":
      statusIcon = Icon.okCircle(16);
      statusIconClass = "st-done";
      statusClass = "task-status num";
      statusContent = task.run_seconds > 0 ? `Done · ${duration(task.run_seconds)}` : "Done";
      break;
    case "running":
      statusIcon = Icon.spinner(16);
      statusIconClass = "st-run";
      statusClass = "task-status live";
      statusContent = runningStatus(member);
      break;
    case "queued":
    case "todo":
      statusIcon = Icon.dashCircle(16);
      statusIconClass = "st-wait";
      statusContent = queuedStatus(task);
      break;
    case "waiting_dep":
      statusIcon = Icon.dashCircle(16);
      statusIconClass = "st-wait";
      statusContent = dependencyStatus(task, links.onOpenTask);
      break;
    case "needs_user":
      statusIcon = Icon.hand(16);
      statusIconClass = "st-ask";
      statusClass = "task-status ask";
      statusContent = needsUserStatus(task, links.onOpenApproval);
      break;
    case "waiting_provider":
      statusIcon = Icon.dashCircle(16);
      statusIconClass = "st-wait";
      statusContent = providerStatus(task);
      break;
    case "blocked":
      statusIcon = Icon.hand(16);
      statusIconClass = "st-err";
      statusClass = "task-status err";
      statusContent = "Blocked";
      break;
    case "failed":
      statusIcon = Icon.xCircle(16);
      statusIconClass = "st-err";
      statusClass = "task-status err";
      statusContent = task.wait?.kind === "retry" ? `Failed · retries ${retryTime(task.wait.retry_at)}` : "Failed";
      break;
    case "cancelled":
    default:
      statusIcon = Icon.minus(16);
      statusIconClass = "st-wait";
      statusContent = "Cancelled";
      break;
  }
  return { statusIcon, statusIconClass, statusClass, statusContent };
}
