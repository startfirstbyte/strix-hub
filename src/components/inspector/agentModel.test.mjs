import assert from "node:assert/strict";
import test from "node:test";
import { resolveAgentModel } from "./agentModel.ts";

test("catalog refresh preserves the model and effort chosen in Add agent", () => {
  assert.deepEqual(resolveAgentModel("claude", "sonnet", null), { model: "sonnet", effort: "high" });
  const selection = { model: "opus", effort: "medium" };
  assert.deepEqual(resolveAgentModel("claude", "haiku", selection), selection);
  const cliDefault = { model: null, effort: null };
  assert.deepEqual(resolveAgentModel("codex", "gpt-5", cliDefault), cliDefault);
});

test("untouched Add agent selections follow provider defaults after discovery", () => {
  assert.deepEqual(resolveAgentModel("codex", "default", null), { model: null, effort: "high" });
  assert.deepEqual(resolveAgentModel("antigravity", undefined, null), { model: null, effort: "high" });
  assert.deepEqual(resolveAgentModel("antigravity", "gemini-high", null), { model: "gemini-high", effort: null });
});
