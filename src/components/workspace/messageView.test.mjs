import assert from "node:assert/strict";
import { test } from "node:test";
import { hasTable, messageTokens, messageView } from "./messageView.ts";

test("only parsed tables, including nested ones, widen the user bubble", () => {
  const table = "| A | B |\n|---|---|\n| x | y |";
  assert.equal(hasTable(messageTokens(table)), true);
  assert.equal(hasTable(messageTokens(table.replace(/^/gm, "> "))), true);
  assert.equal(hasTable(messageTokens("~~~\n" + table + "\n~~~")), false);
  assert.equal(hasTable(messageTokens("a | b")), false);
});

test("raw and expanded views return to formatted and raw text cannot expand", () => {
  const raw = messageView("formatted", "toggleRaw");
  assert.equal(raw, "raw");
  assert.equal(messageView(raw, "expand"), raw);
  assert.equal(messageView(raw, "toggleRaw"), "formatted");
  const expanded = messageView("formatted", "expand");
  assert.equal(expanded, "expanded");
  assert.equal(messageView(expanded, "close"), "formatted");
});
