import assert from "node:assert/strict";
import { test } from "node:test";

import { parseQuestion } from "./questionOptions.ts";

const table = [
  "| Option | Impact | Recommendation |",
  "|---|:---:|---|",
  "| Redact long values | Short values stay visible | Recommended |",
  "| Keep every value | Safest for secrets | |",
].join("\n");

const choices = [
  { label: "Redact long values", impact: "Short values stay visible", recommended: true },
  { label: "Keep every value", impact: "Safest for secrets", recommended: false },
];

test("turns the table into choices and keeps the rest of the question", () => {
  assert.deepEqual(parseQuestion(`May I change the rule?\n\n${table}\n\nReply with a number.`), {
    body: "May I change the rule?\n\nReply with a number.",
    options: choices,
  });
  assert.deepEqual(parseQuestion(table), { body: "", options: choices });
  assert.deepEqual(parseQuestion(`Which?\r\n\r\n${table.replaceAll("\n", "\r\n")}`), {
    body: "Which?",
    options: choices,
  });
});

test("matches the header without regard to case or emphasis", () => {
  const parsed = parseQuestion("| **OPTION** | impact | Recommendation |\n|--|--|--|\n| A | B | recommended |");
  assert.deepEqual(parsed.options, [{ label: "A", impact: "B", recommended: true }]);
});

test("leaves a question without the table unchanged", () => {
  for (const text of [
    "Which server should I use?\n\n",
    "| Name | Value |\n|---|---|\n| a | 1 |",
    "| Option | Impact |\n|---|---|\n| a | b |",
    "| Option | Impact | Recommendation |\nnot a delimiter",
    "| Option | Impact | Recommendation |\n|---|---|---|",
  ]) {
    assert.deepEqual(parseQuestion(text), { body: text, options: [] }, text);
  }
});

test("takes the first matching table and leaves other tables in the question", () => {
  const other = "| Name | Value |\n|---|---|\n| a | 1 |";
  const parsed = parseQuestion(`${other}\n\n${table}\n\n${table}`);
  assert.deepEqual(parsed.options, choices);
  assert.equal(parsed.body, `${other}\n\n${table}`);
});

test("ignores a table inside fenced code", () => {
  for (const fence of ["```", "~~~~"]) {
    const text = `Example:\n${fence}md\n${table}\n${fence}`;
    assert.deepEqual(parseQuestion(text), { body: text, options: [] }, fence);
    assert.deepEqual(parseQuestion(`${text}\n\n${table}`), { body: text, options: choices }, fence);
  }
  // A shorter fence inside does not close the block.
  const nested = `\`\`\`\`\n\`\`\`\n${table}\n\`\`\`\`\n`;
  assert.deepEqual(parseQuestion(nested).options, []);
});

test("reads escaped pipes, missing outer pipes and short rows", () => {
  const parsed = parseQuestion([
    "Option | Impact | Recommendation",
    "--- | --- | ---",
    "| Use `a \\| b` | Pipes \\| stay | Recommended",
    "Only a label |",
    "Choose one of these.",
  ].join("\n"));
  assert.deepEqual(parsed.options, [
    { label: "Use a | b", impact: "Pipes | stay", recommended: true },
    { label: "Only a label", impact: "", recommended: false },
  ]);
  assert.equal(parsed.body, "Choose one of these.");
});

test("strips inline Markdown from labels and impacts but keeps identifiers", () => {
  const row = (label, impact, verdict = "") => {
    const text = `| Option | Impact | Recommendation |\n|-|-|-|\n| ${label} | ${impact} | ${verdict} |`;
    return parseQuestion(text).options[0];
  };
  assert.deepEqual(row("**Bold** and _italic_", "[a link](https://x.test) and *more* ~~old~~"), {
    label: "Bold and italic",
    impact: "a link and more old",
    recommended: false,
  });
  assert.deepEqual(row("Call hub_task_update", "Keep `__init__` and src/*.ts and *.js"), {
    label: "Call hub_task_update",
    impact: "Keep __init__ and src/*.ts and *.js",
    recommended: false,
  });
  assert.equal(row("**Use `x`**", "2 * 3 * 4 \\*kept\\*").impact, "2 * 3 * 4 *kept*");
  assert.equal(row("**Use `x`**", "y").label, "Use x");
});

test("recommends only a row whose recommendation starts with Recommended", () => {
  const verdicts = {
    "**Recommended** — safest": true,
    "✅ Recommended": true,
    "(recommended)": true,
    "Not recommended": false,
    "Fallback; recommended if offline": false,
    "": false,
  };
  for (const [verdict, expected] of Object.entries(verdicts)) {
    const text = `| Option | Impact | Recommendation |\n|-|-|-|\n| A | B | ${verdict} |`;
    assert.equal(parseQuestion(text).options[0].recommended, expected, verdict);
  }
});
