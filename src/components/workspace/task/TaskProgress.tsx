import type { ReactNode } from "react";
import type { ActivityStep } from "../../../lib/api";
import { Icon } from "../../../lib/icons";
import { groupRuns } from "../../../lib/activity";
import { duration } from "../../../lib/duration.ts";
import Elapsed from "../Elapsed";
import { ToolText } from "../ToolText";
import type { taskProgress } from "./taskState";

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

/** The steps and recent tools of an opened task, side by side. */
export default function TaskProgress({ steps, tools, currentTool, hasSteps, hasTools }: ReturnType<typeof taskProgress>) {
  if (!hasSteps && !hasTools) return null;
  return (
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
  );
}
