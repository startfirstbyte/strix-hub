import type { Message, PermissionRequest, PlanView, QueuedRequest } from "../../lib/api";

type Item =
  | { kind: "msg"; at: number; key: string; m: Message }
  | { kind: "perm"; at: number; key: string; p: PermissionRequest }
  | { kind: "plan"; at: number; key: string; plan: PlanView };

function compareItems(a: Item, b: Item): number {
  if (a.at !== b.at) return a.at - b.at;
  if (a.kind === "msg" && b.kind === "msg") return a.m.id - b.m.id;
  if (a.kind === "perm" && b.kind === "perm") return a.p.id - b.p.id;
  if (a.kind === "plan" && b.kind === "plan") return a.plan.id - b.plan.id;
  return a.key.localeCompare(b.key);
}

/** Event line for a decided permission request. */
export const PERM_VERB: Record<string, string> = {
  approved_once: "Allowed once for",
  approved_always: "Always allowed for",
  denied: "Denied",
};

// Hide raw Hub events that are represented by permission cards or timeline rows.
const PERM_EVENT = /^(\S.* (?:requested permission|xin quyền): |Granted permission for |Allowed once |Always allowed `|User denied permission for |Đã cấp quyền |Đã cho phép một lần |Người dùng từ chối quyền )/;
const QUIET_EVENT = /^(?:Tracking PR #\d+ "|Granted permission for |Allowed once |Always allowed `|Đã cấp quyền |Đã cho phép một lần )/;
// update_member_labels emits "<provider>: <labels>" for both assignment and removal.
const LABEL_ASSIGNMENT = /^(?:Codex|Claude|Antigravity): /;
// Who is in a room and how they are set up already shows in its header. Failures stay visible.
const ROOM_SETUP = /^(?:Full access confirmed for all eligible writers in this room\.$|Strix launched |\S.* (?:has left the room|joined without labels|became Master|restarted with a new session(?: because there was no previous session)?|restarted and resumed the previous session)\.$)/;

export function buildChatTimeline(
  messages: readonly Message[],
  perms: readonly PermissionRequest[],
  visiblePlans: readonly PlanView[],
  hideTaskMessages: boolean,
  queued?: ReadonlyMap<number, readonly QueuedRequest[]>,
) {
  const knownTaskIds = new Set<number>();
  for (const p of visiblePlans) {
    for (const t of p.tasks) knownTaskIds.add(t.id);
  }
  const allTaskMessages = new Map<number, Message[]>();
  for (const m of messages) {
    if (m.task_id != null) {
      let list = allTaskMessages.get(m.task_id);
      if (!list) {
        list = [];
        allTaskMessages.set(m.task_id, list);
      }
      list.push(m);
    }
  }
  // A queued message that already has a reply stays in view, so the reply keeps its question.
  const replied = new Set(messages.filter((m) => m.kind === "chat").map((m) => m.reply_to));
  // Keep raw history older than the permission requests in the snapshot.
  const permsSince = perms.reduce((min, p) => Math.min(min, p.created_at), Infinity);
  const visibleMessages = messages.filter(
    (m) =>
      m.kind !== "handoff" && !(queued?.has(m.id) && !replied.has(m.id)) &&
      !(m.kind === "event" && (LABEL_ASSIGNMENT.test(m.body) || ROOM_SETUP.test(m.body))) &&
      !(m.kind === "event" && (QUIET_EVENT.test(m.body) || (m.created_at >= permsSince && PERM_EVENT.test(m.body)))) &&
      !(hideTaskMessages && m.task_id != null && knownTaskIds.has(m.task_id)),
  );
  const visibleMessageIds = new Set(visibleMessages.map((m) => m.id));
  const plansByMessageId = new Map<number, PlanView[]>();
  const standalonePlans: PlanView[] = [];
  for (const plan of visiblePlans) {
    if (!plan.tasks.length) continue;
    if (plan.message_id != null && visibleMessageIds.has(plan.message_id)) {
      let group = plansByMessageId.get(plan.message_id);
      if (!group) {
        group = [];
        plansByMessageId.set(plan.message_id, group);
      }
      group.push(plan);
    } else {
      standalonePlans.push(plan);
    }
  }
  for (const group of plansByMessageId.values()) {
    group.sort((a, b) => a.id - b.id);
  }

  const items: Item[] = [
    ...visibleMessages.map((m) => ({ kind: "msg" as const, at: m.created_at, key: `m${m.id}`, m })),
    // Pending requests render as cards after the timeline.
    ...perms.filter((p) => p.status in PERM_VERB &&
      (p.status === "denied" || (p.delivery && p.delivery !== "delivered")))
      .map((p) => ({ kind: "perm" as const, at: p.decided_at ?? p.created_at, key: `p${p.id}`, p })),
    ...standalonePlans.map((plan) => ({ kind: "plan" as const, at: plan.created_at, key: `t${plan.id}`, plan })),
  ].sort(compareItems);
  const pendingPerms = perms.filter((p) => p.status === "pending");
  const runningTaskMemberIds = new Set<number>();
  if (hideTaskMessages) {
    for (const p of visiblePlans) {
      for (const t of p.tasks) {
        if (t.state === "running") runningTaskMemberIds.add(t.member_id);
      }
    }
  }
  return { items, pendingPerms, allTaskMessages, plansByMessageId, runningTaskMemberIds };
}
