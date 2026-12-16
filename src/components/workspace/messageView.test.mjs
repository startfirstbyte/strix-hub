import assert from "node:assert/strict";
import { test } from "node:test";
import { hasTable, messageTokens } from "./messageView.ts";

test("only parsed tables, including nested ones, widen the user bubble", () => {
  const table = "| A | B |\n|---|---|\n| x | y |";
  assert.equal(hasTable(messageTokens(table)), true);
  assert.equal(hasTable(messageTokens(table.replace(/^/gm, "> "))), true);
  assert.equal(hasTable(messageTokens("~~~\n" + table + "\n~~~")), false);
  assert.equal(hasTable(messageTokens("a | b")), false);
});
