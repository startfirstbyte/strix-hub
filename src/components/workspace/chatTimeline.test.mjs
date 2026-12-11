import assert from "node:assert/strict";
import test from "node:test";
import { buildChatTimeline } from "./chatTimeline.ts";

const prompt = { id: 1, kind: "chat", body: "Review this", created_at: 2 };
const reply = { id: 2, kind: "chat", task_id: 8, body: "Reviewed", created_at: 3 };
const plan = { id: 4, message_id: 1, created_at: 2, tasks: [{ id: 8, member_id: 11, state: "running" }] };

test("groups replies under the attached plan and restores them if plan polling fails", () => {
  const timeline = buildChatTimeline([prompt, reply], [], [plan], true);
  assert.deepEqual(timeline.items.map(({ key }) => key), ["m1"]);
  assert.deepEqual(timeline.plansByMessageId.get(1), [plan]);
  assert.deepEqual(timeline.allTaskMessages.get(8), [reply]);
  assert.deepEqual([...timeline.runningTaskMemberIds], [11]);

  const fallback = buildChatTimeline([prompt, reply], [], [plan], false);
  assert.deepEqual(fallback.items.map(({ key }) => key), ["m1", "m2"]);
  assert.equal(fallback.runningTaskMemberIds.size, 0);
});

test("keeps older permission history and orders simultaneous message IDs", () => {
  const old = { id: 3, kind: "event", body: "Đã cấp quyền đọc", created_at: 1 };
  const current = { id: 4, kind: "event", body: "Đã cấp quyền đọc", created_at: 3 };
  const laterId = { id: 8, kind: "chat", body: "Later ID", created_at: 2 };
  const allowed = { id: 7, status: "approved_once", created_at: 3, decided_at: 4 };
  const pending = { id: 9, status: "pending", created_at: 5 };
  const timeline = buildChatTimeline([laterId, current, prompt, old], [allowed, pending], [], false);
  assert.deepEqual(timeline.items.map(({ key }) => key), ["m3", "m1", "m8", "p7"]);
  assert.deepEqual(timeline.pendingPerms, [pending]);
});
