import assert from "node:assert/strict";
import test from "node:test";
import { groupQueuedMessages, queuedStatus } from "./queueStatus.ts";

test("groups multiple recipients by the original message rather than by agent", () => {
  const first = { member_id: 1, label: "Claude", reason: "busy", message_id: 9, preview: "status?" };
  const second = { member_id: 2, label: "Codex", reason: "retry", message_id: 9, preview: "status?" };
  const third = { ...first, message_id: 10, preview: "another question" };
  assert.deepEqual([...groupQueuedMessages([first, second, third])], [[9, [first, second]], [10, [third]]]);
  assert.equal(queuedStatus(first), "Queued for Claude · Another agent is editing");
  assert.equal(queuedStatus(second), "Queued for Codex · Waiting to retry");
  assert.match(queuedStatus({ ...first, reason: "stopped" }), /^Queued for Claude · Stopped after repeated errors/);
});

test("says a replied message runs later, unless it waits for something the user can act on", () => {
  const request = { member_id: 1, label: "Claude", reason: "busy", message_id: 9, preview: "fix it", replied: true };
  assert.equal(queuedStatus(request), "Queued for Claude · Replied, runs later");
  assert.equal(queuedStatus({ ...request, reason: "quota" }), "Queued for Claude · Waiting for quota reset");
});

test("shows when the quota resets, when the Hub knows it", () => {
  const request = { member_id: 1, label: "Claude", reason: "quota", message_id: 9, preview: "status?" };
  assert.match(
    queuedStatus({ ...request, retry_at: 1_800_000_000 }),
    /^Queued for Claude · Quota resets \w{3} \d+/,
  );
  assert.equal(queuedStatus({ ...request, retry_at: null }), "Queued for Claude · Waiting for quota reset");
});
