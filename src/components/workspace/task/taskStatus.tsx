import { useEffect, useState, type ReactNode } from "react";
import type { Member, TaskView } from "../../../lib/api";
import { Icon } from "../../../lib/icons";
import { shortDetail } from "../../../lib/activity";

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

export function taskStatus(task: TaskView, member?: Member) {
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
            {cur.detail && <span className="mono" title={cur.detail}>{shortDetail(cur.detail)}</span>}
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
      statusContent = "Queued";
      break;
    case "waiting_dep":
      statusIcon = Icon.dashCircle(16);
      statusIconClass = "st-wait";
      statusContent = task.waiting_for ? `Waiting for ${task.waiting_for.toLowerCase()}` : "Waiting";
      break;
    case "needs_user":
      statusIcon = Icon.hand(16);
      statusIconClass = "st-ask";
      statusClass = "task-status ask";
      statusContent = "Waiting for your OK";
      break;
    case "waiting_provider":
      statusIcon = Icon.dashCircle(16);
      statusIconClass = "st-wait";
      statusContent = task.waiting_for ? `Waiting for ${task.waiting_for}` : "Waiting for provider";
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
      statusContent = "Failed";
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
