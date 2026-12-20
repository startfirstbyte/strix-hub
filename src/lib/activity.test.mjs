import assert from "node:assert/strict";
import test from "node:test";
import { groupRuns, toolLabel } from "./activity.ts";

test("a title replaces the command and the command stays on hover", () => {
  assert.deepEqual(toolLabel({ detail: "cargo test --all", title: "  Run tests " }), {
    text: "Run tests",
    hover: "cargo test --all",
    titled: true,
  });
});

test("a blank, null, or missing title shows the short command", () => {
  const expected = { text: "ls", hover: "ls", titled: false };
  assert.deepEqual(toolLabel({ detail: "ls", title: "  " }), expected);
  assert.deepEqual(toolLabel({ detail: "ls", title: null }), expected);
  assert.deepEqual(toolLabel({ detail: "ls" }), expected);
});

test("an untitled command is shortened but hover keeps the full text", () => {
  const detail = "cat /Users/me/project/src/main.rs";
  const label = toolLabel({ detail });
  assert.equal(label.text, "cat …/src/main.rs");
  assert.equal(label.hover, detail);
});

test("identical tool, detail, and title merge into one counted row", () => {
  const run = { tool: "Bash", detail: "ls", title: "List", seconds: 1 };
  const rows = groupRuns([run, { ...run, seconds: 2 }]);
  assert.equal(rows.length, 1);
  assert.equal(rows[0].count, 2);
  assert.equal(rows[0].seconds, 3);
});

test("the same title with a different command stays separate", () => {
  const rows = groupRuns([
    { tool: "Bash", detail: "ls a", title: "List", seconds: 1 },
    { tool: "Bash", detail: "ls b", title: "List", seconds: 1 },
  ]);
  assert.equal(rows.length, 2);
});

test("the same command with a different title stays separate", () => {
  const rows = groupRuns([
    { tool: "Bash", detail: "ls", title: "List", seconds: 1 },
    { tool: "Bash", detail: "ls", title: "Show files", seconds: 1 },
    { tool: "Bash", detail: "ls", seconds: 1 },
  ]);
  assert.equal(rows.length, 3);
});

test("runs saved without a title still merge", () => {
  const rows = groupRuns([
    { tool: "Bash", detail: "ls", seconds: 1 },
    { tool: "Bash", detail: "ls", title: null, seconds: 1 },
  ]);
  assert.equal(rows.length, 1);
  assert.equal(rows[0].count, 2);
});
