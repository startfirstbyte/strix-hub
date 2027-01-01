import assert from "node:assert/strict";
import test from "node:test";
import { checkLines, inlineTestStart, parseAddedLines } from "./rules-check.mjs";

const diff = (file, ...lines) =>
  [`diff --git a/${file} b/${file}`, `--- a/${file}`, `+++ b/${file}`, `@@ -1,0 +10,${lines.length} @@`, ...lines].join("\n");

const ids = (text) => checkLines(parseAddedLines(text)).map((f) => f.id);

test("parseAddedLines tracks file and line numbers of added lines only", () => {
  const lines = parseAddedLines(diff("src/a.ts", " kept", "+added", "-removed", "+second"));
  assert.deepEqual(lines.map(({ line, text }) => [line, text]), [[11, "added"], [12, "second"]]);
});

test("flags a raw Hub call outside src/lib/api but not inside it", () => {
  assert.deepEqual(ids(diff("src/components/X.tsx", '+  await invoke("rooms");')), ["ts-7-raw-hub-call"]);
  assert.deepEqual(ids(diff("src/lib/api/rooms.ts", '+  await invoke("rooms");')), []);
});

test("flags private text in Rust logs and skips test files", () => {
  assert.ok(ids(diff("crates/hub/src/a.rs", "+    info!(room = %id, ?command, \"ran\");")).includes("rust-11-private-log"));
  assert.deepEqual(ids(diff("crates/hub/src/tests.rs", "+    info!(?command);")), []);
});

test("a suppression with a reason silences only its rule", () => {
  const text = diff("src/a.tsx", "+// rules-check: allow ts-12-index-key static list never reorders", "+<li key={i} />");
  assert.deepEqual(ids(text), []);
});

test("a suppression without a reason is an error", () => {
  assert.ok(ids(diff("src/a.tsx", "+<li key={i} /> // rules-check: allow ts-12-index-key")).includes("suppression-without-reason"));
});

test("strict inequality is not a non-null assertion", () => {
  assert.deepEqual(ids(diff("src/a.ts", "+if (a !== b) run(x!.y);")), ["ts-6-non-null-assertion"]);
  assert.deepEqual(ids(diff("src/a.ts", "+if (a !== b) run();")), []);
});

test("TODO needs an issue reference", () => {
  assert.deepEqual(ids(diff("src/a.ts", "+// TODO fix later")), ["shared-todo-without-issue"]);
  assert.deepEqual(ids(diff("src/a.ts", "+// TODO(#123) fix later")), []);
});

test("Rust rules skip lines inside an inline test module", () => {
  const source = ["fn run() {}", "", "#[cfg(test)]", "mod tests {", "    fn t() {}", "}"].join("\n");
  assert.equal(inlineTestStart(source), 3);
  assert.equal(inlineTestStart("fn run() {}\n#[cfg(test)]\nfn helper() {}"), Infinity);
  const lines = parseAddedLines(diff("crates/hub/src/a.rs", "+    info!(?command);"));
  assert.deepEqual(checkLines(lines, undefined, new Map([["crates/hub/src/a.rs", 3]])), []);
  assert.equal(checkLines(lines, undefined, new Map([["crates/hub/src/a.rs", 50]])).length, 2);
});

test("a path with a space keeps its name without the header's trailing tab", () => {
  const text = ["--- /dev/null", "+++ b/src/new file.ts\t", "@@ -0,0 +1 @@", '+console.log("x");'].join("\n");
  assert.deepEqual(parseAddedLines(text).map((entry) => entry.file), ["src/new file.ts"]);
});

test("a suppression for another rule does not silence a finding", () => {
  const text = diff("src/a.tsx", "+// rules-check: allow ts-6-double-cast not this one", "+<li key={i} />");
  assert.deepEqual(ids(text), ["ts-12-index-key"]);
});

test("the added line's own suppression wins over the one above", () => {
  const text = diff("src/a.tsx",
    " // rules-check: allow ts-12-index-key static list never reorders",
    "+<li key={i} /> // rules-check: allow ts-6-double-cast reason");
  assert.deepEqual(ids(text), ["ts-12-index-key"]);
});

test("findings name the line and come in order: the bare suppression first, then the rules", () => {
  const findings = checkLines(parseAddedLines(diff("src/a.tsx",
    "+   const x = y as unknown as Z; <li key={i} /> // rules-check: allow ts-6-double-cast")));
  assert.deepEqual(findings.map((f) => [f.file, f.line, f.id, f.level]), [
    ["src/a.tsx", 10, "suppression-without-reason", "error"],
    ["src/a.tsx", 10, "ts-6-double-cast", "error"],
    ["src/a.tsx", 10, "ts-12-index-key", "warn"],
  ]);
  assert.equal(findings[1].text, "const x = y as unknown as Z; <li key={i} /> // rules-check: allow ts-6-double-cast");
  assert.ok(findings.every((f) => f.message && f.rule));
});

test("only Rust files stop at an inline test module", () => {
  const lines = parseAddedLines(diff("src/a.ts", '+console.log("x");'));
  assert.deepEqual(checkLines(lines, undefined, new Map([["src/a.ts", 1]])).map((f) => f.id), ["frontend-console"]);
});
