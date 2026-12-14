import assert from "node:assert/strict";
import test from "node:test";
import { groupTaskMessages } from "./taskMessages.ts";

test("task files keep first occurrence across message kinds and deduplicate within each task", () => {
  const shared = { id: 4 };
  const other = { id: 2 };
  const first = { id: 1, kind: "chat", task_id: 7, attachments: [shared] };
  const second = { id: 2, kind: "chat", task_id: 8, attachments: [other, shared] };
  const last = { id: 3, kind: "chat", task_id: 7 };
  const groups = groupTaskMessages([
    first, second, { kind: "event", task_id: 7, attachments: [other, { id: 4, name: "duplicate" }] },
    { kind: "chat", task_id: null }, last,
  ]);
  assert.equal(groups.size, 2);
  assert.deepEqual(groups.get(7), { chat: [first, last], attachments: [shared, other] });
  assert.deepEqual(groups.get(8), { chat: [second], attachments: [other, shared] });
});
