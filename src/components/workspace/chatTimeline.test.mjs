import assert from "node:assert/strict";
import test from "node:test";
import { buildChatTimeline } from "./chatTimeline.ts";

const prompt = { id: 1, kind: "chat", body: "Review this", created_at: 2 };
const reply = { id: 2, kind: "chat", task_id: 8, body: "Reviewed", created_at: 3 };
const plan = { id: 4, message_id: 1, created_at: 2, tasks: [{ id: 8, member_id: 11, state: "running" }] };

test("rooms hide assignment events and keep agent messages and startup failures", () => {
  const events = ["Codex: Planning, Code", "Claude: My custom label", "Antigravity: no labels assigned",
    "Codex could not run: unsupported model"].map((body, id) => ({ ...prompt, id, kind: "event", body }));
  const messages = [...events, { ...prompt, id: 4, body: events[0].body }];
  assert.deepEqual(buildChatTimeline(messages, [], [], false).items.map(i => i.key), ["m3", "m4"]);
});

test("rooms hide room setup notices and keep the ones that report a problem", () => {
  const setup = [
    "Full access confirmed for all eligible writers in this room.",
    "Strix launched Antigravity (Planning, Code).",
    "Antigravity restarted with a new session.",
    "Codex restarted with a new session because there was no previous session.",
    "Codex restarted and resumed the previous session.",
    "Claude became Master.",
    "Codex automatically became Master.",
    "Antigravity has left the room.",
  ];
  const kept = [
    "Claude started a new session because the previous one grew to about 90k tokens. Strix restored context from the room.",
    "Permission request #4 expired. The provider closed.",
    "PR #246 was merged.",
  ];
  const events = [...setup, ...kept].map((body, id) => ({ ...prompt, id, kind: "event", body }));
  assert.deepEqual(buildChatTimeline(events, [], [], false).items.map((i) => i.m.body), kept);
});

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

test("hides successful approvals including older events and orders simultaneous message IDs", () => {
  const old = { id: 3, kind: "event", body: "Đã cấp quyền đọc", created_at: 1 };
  const current = { id: 4, kind: "event", body: "Đã cấp quyền đọc", created_at: 3 };
  const laterId = { id: 8, kind: "chat", body: "Later ID", created_at: 2 };
  const allowed = { id: 7, status: "approved_once", created_at: 3, decided_at: 4 };
  const pending = { id: 9, status: "pending", created_at: 5 };
  const timeline = buildChatTimeline([laterId, current, prompt, old], [allowed, pending], [], false);
  assert.deepEqual(timeline.items.map(({ key }) => key), ["m1", "m8"]);
  assert.deepEqual(timeline.pendingPerms, [pending]);
});

test("hides tracking notices and delivered grants while preserving PR outcomes and delivery problems", () => {
  const tracking = { ...prompt, kind: "event", body: 'Tracking PR #114 "Group rooms".' };
  const merged = { ...tracking, id: 2, body: "PR #114 was merged." };
  const quoted = { ...tracking, id: 3, kind: "chat" };
  const trusted = { ...tracking, id: 4, body: "Always allowed `Skill #1 Deploy` in this project." };
  const grant = { id: 4, status: "approved_always", created_at: 4, delivery: "delivered" };
  const failed = { ...grant, id: 5, delivery: "failed" };
  const denied = { ...grant, id: 6, status: "denied" };
  const result = buildChatTimeline([tracking, merged, quoted, trusted], [grant, failed, denied], [], false);
  assert.deepEqual(result.items.map(item => item.key), ["m2", "m3", "p5", "p6"]);
});

test("a queued message stays hidden until something replies to it", () => {
  const asked = { ...prompt, id: 20 };
  const queued = new Map([[asked.id, []]]);
  const keys = (messages) => buildChatTimeline(messages, [], [], false, queued).items.map((i) => i.key);
  assert.deepEqual(keys([asked]), []);
  assert.deepEqual(keys([asked, { ...reply, id: 21, reply_to: asked.id, task_id: null }]), ["m20", "m21"]);
});
