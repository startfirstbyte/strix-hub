import { Fragment, useEffect, useState, type ReactNode } from "react";
import type { Member, TaskView } from "../../../lib/api";
import { Icon } from "../../../lib/icons";
import { ToolText } from "../ToolText";
import { retryTime } from "../../../lib/api/format.ts";
import SummaryLink from "./SummaryLink";
import type { BlockerLinks } from "./TaskBlocker";

export function duration(seconds: number): string {
  const s = Math.max(0, Math.floor(seconds));
  if (s < 60) return `${s}s`;
  const two = (n: number) => String(n).padStart(2, "0");
  if (s < 3600) return `${Math.floor(s / 60)}m ${two(s % 60)}s`;
  return `${Math.floor(s / 3600)}h ${two(Math.floor((s % 3600) / 60))}m`;
}

const nowSeconds = () => Math.floor(Date.now() / 1000);

export function Elapsed({ since, className = "num muted" }: { since: number; className?: string }) {
  const [now, setNow] = useState(nowSeconds);
  useEffect(() => {
    const t = window.setInterval(() => setNow(nowSeconds()), 500);
    return () => window.clearInterval(t);
  }, []);
  return <span className={className}>{duration(now - since)}</span>;
}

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
    case "running": {
      statusIcon = Icon.spinner(16);
      statusIconClass = "st-run";
      statusClass = "task-status live";
      const act = member?.activity;
      const cur = act?.current;
      const since = cur?.started_at ?? act?.started_at;
      if (cur) {
        statusContent = (
          <>
            <span>Running {cur.tool}</span>
            {(cur.detail || cur.title) && <ToolText run={cur} />}
            {since !== undefined && <Elapsed key={since} since={since} />}
          </>
        );
      } else if (act) {
        statusContent = (
          <>
            <span>Thinking…</span>
            {since !== undefined && <Elapsed key={since} since={since} />}
          </>
        );
      } else {
        statusContent = "Running";
      }
      break;
    }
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
