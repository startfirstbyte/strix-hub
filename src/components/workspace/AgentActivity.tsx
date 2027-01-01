import { useLayoutEffect, useRef, useState, type ReactNode, type RefObject, type UIEvent } from "react";
import type { Activity, ActivityStep, Member } from "../../lib/api";
import { Icon } from "../../lib/icons";
import { groupRuns } from "../../lib/activity";
import { duration } from "../../lib/duration.ts";
import Elapsed from "./Elapsed";
import { ToolText } from "./ToolText";

const STEP_LABEL: Record<ActivityStep["status"], string> = {
  pending: "Pending",
  in_progress: "In progress",
  done: "Done",
};

const STEP_ICON: Record<ActivityStep["status"], () => ReactNode> = {
  pending: () => Icon.dashCircle(16),
  in_progress: () => Icon.spinner(16),
  done: () => Icon.check(16),
};

/** Keeps the recent list at its latest call, until the reader scrolls up. */
function useFollowLatest(open: boolean, recent: Activity["recent"]) {
  const listRef = useRef<HTMLUListElement>(null);
  const atEnd = useRef(true);
  const last = recent[recent.length - 1];

  // The old list comes first: open it up, stand at the latest, roll up and read it down.
  useLayoutEffect(() => {
    const el = listRef.current;
    if (el && atEnd.current) el.scrollTop = el.scrollHeight;
  }, [open, recent.length, last?.tool, last?.detail, last?.title]);

  function follow() {
    atEnd.current = true;
  }

  function onScroll(e: UIEvent<HTMLUListElement>) {
    const el = e.currentTarget;
    atEnd.current = el.scrollHeight - el.scrollTop - el.clientHeight < 8;
  }

  return { listRef, follow, onScroll };
}

function ActivitySteps({ name, steps }: { name: string; steps: ActivityStep[] }) {
  return (
    <div className="act-card" role="group" aria-label={`${name} progress`}>
      <div className="act-name">{name}</div>
      <ul className="act-steps">
        {steps.map((s, i) => (
          // rules-check: allow ts-12-index-key steps of one plan keep their order
          <li key={i} className={`act-step is-${s.status}`}>
            <span className="act-ic">{STEP_ICON[s.status]()}</span>
            <span className="sr">{STEP_LABEL[s.status]}: </span>
            <span className="act-title">{s.title}</span>
          </li>
        ))}
      </ul>
    </div>
  );
}

function CurrentTool({ current }: { current: Activity["current"] }) {
  if (!current) return <span className="act-tool">Thinking…</span>;
  return (
    <>
      <span className="act-tool">Running {current.tool}</span>
      {(current.detail || current.title) && <ToolText run={current} className="act-detail" />}
    </>
  );
}

function RecentActions({ id, name, recent, listRef, onScroll }: {
  id: string;
  name: string;
  recent: Activity["recent"];
  listRef: RefObject<HTMLUListElement | null>;
  onScroll: (e: UIEvent<HTMLUListElement>) => void;
}) {
  if (recent.length === 0) return <div id={id} className="act-empty small muted">No finished tool calls yet.</div>;
  return (
    <ul id={id} className="act-recent" ref={listRef} tabIndex={0} aria-label={`Recent actions by ${name}`} onScroll={onScroll}>
      {groupRuns(recent).map((r, i) => (
        // rules-check: allow ts-12-index-key finished tool runs are only appended
        <li key={i}>
          <span className="act-tool">{r.tool}</span>
          <ToolText run={r} className="act-detail" />
          {r.count > 1 && <span className="act-count">×{r.count}</span>}
          {r.seconds >= 1 && <span className="act-time">{duration(r.seconds)}</span>}
        </li>
      ))}
    </ul>
  );
}

/**
 * One-turn progress of the agent opened by the Strix: step list tag (if any), below the tool line is
 * The Hub hasn't sent `activity`, and all it has to do is "is working"...
 */
export default function AgentActivity({ member }: { member: Member }) {
  const [open, setOpen] = useState(false);
  const name = member.label;
  const activity = member.activity;
  const recent = activity?.recent ?? [];
  const { listRef, follow, onScroll } = useFollowLatest(open, recent);

  if (!activity) {
    return <div className="event" role="status">{name} is working…</div>;
  }

  const { steps, current } = activity;
  const listId = `act-recent-${member.id}`;

  return (
    <div className="act">
      {/* The notification area contains only fixed words; the clock is outside so that the screen reader does not read every second. */}
      <span className="sr" role="status">{name} is working…</span>
      {steps.length > 0 && <ActivitySteps name={name} steps={steps} />}
      <button type="button" className="act-line" aria-expanded={open} aria-controls={open ? listId : undefined}
        onClick={() => { follow(); setOpen(!open); }}>
        {steps.length === 0 && <b className="act-who">{name}</b>}
        <CurrentTool current={current} />
        {/* key: change the tool and rebuild the clock, without reusing the old "now" mark. */}
        <Elapsed key={current ? current.started_at : "think"} since={current?.started_at ?? activity.started_at}
          className="act-time" />
        <span className="act-chevron">{Icon.chevronDown(14)}</span>
      </button>
      {open && <RecentActions id={listId} name={name} recent={recent} listRef={listRef} onScroll={onScroll} />}
    </div>
  );
}
