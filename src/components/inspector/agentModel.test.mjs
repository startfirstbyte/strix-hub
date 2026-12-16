import assert from "node:assert/strict";
import test from "node:test";
import { resolveAgentModel } from "./agentModel.ts";

test("catalog refresh preserves the model and effort chosen in Add agent", () => {
  const selection = { model: "opus", effort: "high" };
  assert.deepEqual(resolveAgentModel("claude", ["sonnet", "haiku"], selection), selection);
  const cliDefault = { model: null, effort: null };
  assert.deepEqual(resolveAgentModel("codex", ["gpt-5"], cliDefault), cliDefault);
});

test("untouched Add selections start on each provider's chosen model", () => {
  assert.deepEqual(resolveAgentModel("claude", ["haiku", "sonnet"], null), { model: "sonnet", effort: "medium" });
  assert.deepEqual(resolveAgentModel("codex", ["default"], null), { model: "gpt-6.2-sol", effort: "medium" });
  const agy = ["gemini-4-neon-low", "gemini-4-neon-medium"];
  assert.deepEqual(resolveAgentModel("antigravity", agy, null), { model: "gemini-4-neon-medium", effort: null });
});

test("a catalog without the starting model falls back to its first entry", () => {
  assert.deepEqual(resolveAgentModel("antigravity", ["gemini-high"], null), { model: "gemini-high", effort: null });
  assert.deepEqual(resolveAgentModel("claude", ["haiku"], null), { model: "haiku", effort: "high" });
  assert.deepEqual(resolveAgentModel("antigravity", undefined, null), { model: "gemini-4-neon-medium", effort: null });
});
