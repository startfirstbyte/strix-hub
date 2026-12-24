import type { QueuedRequest } from "../../../lib/api";
import { retryTime } from "../../../lib/api/format.ts";

const QUEUE_REASONS: Record<QueuedRequest["reason"], string> = {
  queued: "",
  working: "Agent is working",
  busy: "Another agent is editing",
  retry: "Waiting to retry",
  stopped: "Stopped after repeated errors. Send a message or resume the agent",
  quota: "Waiting for quota reset",
};

export function queuedStatus(request: QueuedRequest): string {
  // A reply does not end a quota, retry or stopped wait, which the user may need to act on.
  const replied = request.replied && ["queued", "working", "busy"].includes(request.reason);
  const where = request.reason === "busy" && request.blocked_room ? ` in ${request.blocked_room}` : "";
  const waits = request.reason === "quota" && request.retry_at
    ? `Quota resets ${retryTime(request.retry_at)}`
    : `${QUEUE_REASONS[request.reason]}${where}`;
  const reason = replied ? "Replied, runs later" : waits;
  return `Queued for ${request.label}${reason ? ` · ${reason}` : ""}`;
}

export function groupQueuedMessages(requests: readonly QueuedRequest[]) {
  const groups = new Map<number, QueuedRequest[]>();
  for (const request of requests) {
    const group = groups.get(request.message_id);
    if (group) group.push(request);
    else groups.set(request.message_id, [request]);
  }
  return groups;
}
