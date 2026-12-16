import assert from "node:assert/strict";
import test from "node:test";
import { queuedLine } from "./queuedStrip.ts";

test("a queued request names the agent and keeps the start of the message", () => {
  const line = queuedLine({ member_id: 1, label: "Claude", reason: "busy", message_id: 9, preview: "status?" });
  assert.deepEqual(line, { tag: "Queued", text: "Claude: status?" });
});

test("a failed turn is shown as waiting to retry, and an empty preview as an attachment", () => {
  const line = queuedLine({ member_id: 1, label: "Codex", reason: "retry", message_id: 9, preview: "  " });
  assert.deepEqual(line, { tag: "Waiting to retry", text: "Codex: (attachment)" });
});
