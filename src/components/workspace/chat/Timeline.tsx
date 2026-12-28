import { useEffect, useMemo, useRef, useState, type RefObject } from "react";
import { flushSync } from "react-dom";
import { hub, type Message, type MessageSkill, type PermissionDecision, type PlanView, type Member, type QueuedRequest, type TaskAction } from "../../../lib/api";
import { Icon } from "../../../lib/icons";
import AgentActivity from "../AgentActivity";
import TaskBlock from "../TaskBlock";
import type { ChatProps } from "../Chat";
import { buildChatTimeline } from "../chatTimeline";
import PermissionCard from "./PermissionCard";
import TimelineItem from "./TimelineItem";
import TimelineStatus from "./TimelineStatus";
import { useVirtualRows } from "./useVirtualRows";

const EMPTY_PLANS: readonly PlanView[] = [];
const EMPTY_TASK_MESSAGES: Message[] = [];

type TimelineProps = Pick<ChatProps,
  | "members" | "files" | "permissions" | "compact"
  | "onPermissionDecided" | "onChatEvent" | "onOpenFile" | "onOpenPath"
> & {
  messages: readonly Message[];
  messagesById: ReadonlyMap<number, Message>;
  queued: ReadonlyMap<number, readonly QueuedRequest[]>;
  loading: boolean;
  failed: boolean;
  master?: Member;
  plans: readonly PlanView[] | null;
  hideTaskMessages: boolean;
  reloadTasks: () => Promise<boolean>;
  stickRef: RefObject<boolean>;
  onOpenSkill?: (skill: MessageSkill) => void;
  onError: (error: string | null) => void;
  onShowQuestion: (taskId: number) => void;
};

export default function Timeline(props: TimelineProps) {
  const { messages, permissions: perms, plans, hideTaskMessages, stickRef, onError: setError } = props;
  const bottom = useRef<HTMLDivElement>(null);
  const scroller = useRef<HTMLDivElement>(null);
  const timeline = useRef<HTMLDivElement>(null);
  const mounted = useRef(true);
  const [away, setAway] = useState(false);

  useEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
    };
  }, []);

  const visiblePlans = plans ?? EMPTY_PLANS;
  const { items, pendingPerms, allTaskMessages, plansByMessageId } = useMemo(
    () => buildChatTimeline(messages, perms, visiblePlans, hideTaskMessages, props.queued),
    [messages, perms, visiblePlans, hideTaskMessages, props.queued],
  );
  // Every working agent Strix launched, including one running a task: its task row can be scrolled far
  // out of view. The Hub sends `activity` throughout the turn, even if the agent notifies itself done/waiting in between.
  const working = props.members.filter((m) => m.launched && (m.activity || m.status === "working"));

  const { rows, totalSize, measureRow, keepRow } = useVirtualRows(items, scroller, stickRef);

  useEffect(() => {
    if (stickRef.current) bottom.current?.scrollIntoView({ block: "end" });
  }, [items.length, visiblePlans.length, pendingPerms.length, working.length, stickRef]);

  // Content is high where the number of items is unchanged (progress card, list opening, photo uploading finished):
  // is at the end is kept at the end, is reading at the top is not touched.
  useEffect(() => {
    if (!timeline.current) return;
    const observer = new ResizeObserver(() => {
      const el = scroller.current;
      if (el && stickRef.current) el.scrollTop = el.scrollHeight;
    });
    // Border box: the bottom padding changes with the floating composer's height.
    observer.observe(timeline.current, { box: "border-box" });
    return () => observer.disconnect();
  }, [stickRef]);

  /** False once this timeline is gone, so a late result must be ignored. */
  const isActive = () => mounted.current;

  /** An error from the Hub (e.g. too wide rule) is present in the composer's error cell; success is immediately re-loaded. */
  async function decidePerm(id: number, decision: PermissionDecision, rule?: string, note?: string) {
    setError(null);
    try {
      await hub.decidePermission(id, decision, rule, note);
      if (!isActive()) return;
      if (!(await props.onPermissionDecided()) && isActive()) {
        setError("Decision saved. Could not reload permissions.");
      }
    } catch (e) {
      if (isActive()) setError(String(e));
    }
  }

  async function handleTaskAction(taskId: number, action: TaskAction) {
    setError(null);
    try {
      await hub.taskAction(taskId, action);
      if (!isActive()) return;
      props.onChatEvent({ kind: "taskUpdated" });
      if (!(await props.reloadTasks()) && isActive()) {
        setError("Task action saved. Could not reload tasks.");
      }
    } catch (e) {
      if (isActive()) setError(String(e));
    }
  }

  /** Bring a blocker into view and move focus to it, so keyboard users land there too. */
  function reveal(element: HTMLElement | null | undefined) {
    element?.scrollIntoView({ block: "nearest" });
    element?.focus({ preventScroll: true });
  }

  function openTask(taskId: number) {
    const plan = visiblePlans.find((p) => p.tasks.some((t) => t.id === taskId));
    const item = plan && items.find((i) =>
      i.kind === "plan" ? i.plan.id === plan.id : i.kind === "msg" && i.m.id === plan.message_id);
    if (!item) return;
    // Stay on the task instead of following the newest message.
    stickRef.current = false;
    // Its row may be scrolled out and unmounted.
    flushSync(() => keepRow(item.key));
    const row = timeline.current?.querySelector<HTMLDetailsElement>(`[data-task-id="${taskId}"]`);
    if (!row) return;
    row.open = true;
    reveal(row.querySelector("summary"));
  }

  function openApproval(requestId: number) {
    const card = timeline.current?.querySelector<HTMLElement>(`[data-permission-id="${requestId}"]`);
    if (!card) {
      setError("That approval request is no longer pending.");
      return;
    }
    stickRef.current = false;
    reveal(card);
  }

  // Stable arrays per plan, so TaskRow's memoized filters survive renders caused by typing.
  const messagesByPlan = useMemo(
    () => new Map(visiblePlans.map((plan) => [plan.id, plan.tasks.flatMap((t) => allTaskMessages.get(t.id) ?? [])])),
    [visiblePlans, allTaskMessages],
  );

  function renderTaskBlock(plan: PlanView, key: string) {
    return (
      <TaskBlock
        key={key}
        plan={plan}
        members={props.members}
        messages={messagesByPlan.get(plan.id) ?? EMPTY_TASK_MESSAGES}
        compact={props.compact}
        onAction={handleTaskAction}
        onOpenFile={props.onOpenFile}
        onOpenPath={props.onOpenPath}
        onOpenTask={openTask}
        onOpenApproval={openApproval}
        onShowQuestion={props.onShowQuestion}
      />
    );
  }

  const isEmpty = items.length === 0 && pendingPerms.length === 0 && working.length === 0;

  return (
    <>
    <div className="scroll" ref={scroller}
      onScroll={(e) => {
        const el = e.currentTarget;
        stickRef.current = el.scrollHeight - el.scrollTop - el.clientHeight < 80;
        setAway(!stickRef.current);
      }}>
      <div className="timeline" ref={timeline}>
        <TimelineStatus loading={props.loading} failed={props.failed} empty={isEmpty} master={props.master} />
        {items.length > 0 && (
          <div className="timeline-rows" style={{ height: totalSize }}>
            {rows.map((row) => {
              const item = items[row.index];
              return (
                <div key={item.key} className="timeline-row" data-index={row.index} ref={measureRow}
                  style={{ top: row.start }} onClickCapture={() => keepRow(item.key)} onFocusCapture={() => keepRow(item.key)}>
                  <TimelineItem item={item} plansByMessageId={plansByMessageId} messagesById={props.messagesById}
                    renderPlan={renderTaskBlock} files={props.files} onOpenFile={props.onOpenFile} onOpenPath={props.onOpenPath} onOpenSkill={props.onOpenSkill} />
                </div>
              );
            })}
          </div>
        )}
        {pendingPerms.map((p) => <PermissionCard key={p.id} p={p} onDecide={decidePerm} />)}
        {working.map((m) => <AgentActivity key={`w${m.id}`} member={m} />)}
        <div ref={bottom} />
      </div>
    </div>
    {away && (
      <button type="button" className="jump-bottom" aria-label="Jump to latest" title="Jump to latest"
        onClick={() => {
          const el = scroller.current;
          if (!el) return;
          // Rows measured after the jump change the height, so keep following the bottom.
          stickRef.current = true;
          setAway(false);
          el.scrollTop = el.scrollHeight;
          // The button unmounts once at the bottom; hand focus to the message input so it is not lost.
          el.parentElement?.querySelector<HTMLTextAreaElement>("#msg")?.focus();
        }}>
        {Icon.chevronDown(16)}
      </button>
    )}
    </>
  );
}
