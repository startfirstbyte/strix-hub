// Test for src/lib/reply.ts. Run: npm test.
import { test } from "node:test";
import assert from "node:assert/strict";
import { linkTarget, splitStatus } from "./reply.ts";

test("splits a status prefix at the start of a message", () => {
  assert.deepEqual(splitStatus("DONE — fixed"), { status: "done", rest: "fixed" });
  assert.deepEqual(splitStatus("ASK: which port?"), { status: "ask", rest: "which port?" });
  assert.deepEqual(splitStatus("BLOCKED - missing permission"), { status: "blocked", rest: "missing permission" });
  assert.deepEqual(splitStatus("PLAN\n1. a\n2. b"), { status: "plan", rest: "1. a\n2. b" });
  assert.deepEqual(splitStatus("WIP in progress"), { status: "wip", rest: "in progress" });
  assert.deepEqual(splitStatus("**DONE** — finished"), { status: "done", rest: "finished" });
  assert.deepEqual(splitStatus("DONE"), { status: "done", rest: "" });
});

test("preserves text without a valid leading status", () => {
  assert.equal(splitStatus("Already DONE now").status, null);
  assert.equal(splitStatus("DONEX finished").status, null);
  assert.equal(splitStatus("done finished").status, null);
  assert.equal(splitStatus("ASKED a question").status, null);
  assert.equal(splitStatus("**DONE finished").status, null);
  assert.equal(splitStatus("A regular reply").rest, "A regular reply");
});

test("parses file URLs with optional line fragments", () => {
  assert.deepEqual(linkTarget("file:///Users/a/strix/crates/hub/src/agents.rs#L185-L239"), {
    kind: "file",
    file: { path: "/Users/a/strix/crates/hub/src/agents.rs", name: "agents.rs", lines: "185–239", absolute: true },
  });
  const one = linkTarget("file:///Users/a/x.ts#L12");
  assert.equal(one.kind === "file" && one.file.lines, "12");
  const cols = linkTarget("file:///Users/a/x.ts#L12C3-L40C1");
  assert.equal(cols.kind === "file" && cols.file.lines, "12–40");
  const none = linkTarget("file:///Users/a/x.ts");
  assert.equal(none.kind === "file" && none.file.lines, null);
});

test("decodes spaces and Unicode in Windows file URLs", () => {
  const win = linkTarget("file:///C:/Users/Nam%20Nguyen/D%E1%BB%B1%20%C3%A1n/main.rs#L3");
  assert.equal(win.kind, "file");
  assert.equal(win.file.path, "C:/Users/Nam Nguyen/Dự án/main.rs");
  assert.equal(win.file.name, "main.rs");
  // `%` doesn't mess with the decoding.
  const bad = linkTarget("/tmp/100%.txt");
  assert.equal(bad.kind === "file" && bad.file.path, "/tmp/100%.txt");
});

test("parses bare paths with optional line suffixes", () => {
  const abs = linkTarget("/Users/a/src/lib.rs:42");
  assert.deepEqual(abs, { kind: "file", file: { path: "/Users/a/src/lib.rs", name: "lib.rs", lines: "42", absolute: true } });
  const range = linkTarget("crates/hub/src/hub.rs:10-20");
  assert.deepEqual(range, { kind: "file", file: { path: "crates/hub/src/hub.rs", name: "hub.rs", lines: "10–20", absolute: false } });
  const drive = linkTarget("C:\\work\\a.rs");
  assert.equal(drive.kind === "file" && drive.file.absolute, true);
  assert.equal(drive.kind === "file" && drive.file.name, "a.rs");
});

test("accepts HTTP and HTTPS web links", () => {
  assert.deepEqual(linkTarget("https://github.com/x/y"), { kind: "url", url: "https://github.com/x/y" });
  assert.deepEqual(linkTarget("HTTP://example.com"), { kind: "url", url: "http://example.com/" });
});

test("rejects unsupported links including obfuscated schemes", () => {
  for (const href of [
    "javascript:alert(1)",
    " javascript:alert(1)",
    "JaVaScRiPt:alert(1)",
    "java\tscript:alert(1)",
    "java\nscript:alert(1)",
    "\u0001javascript:alert(1)",
    "data:text/html,<script>alert(1)</script>",
    "vbscript:msgbox(1)",
    "mailto:a@b.c",
    "tauri://localhost/x",
    "",
    "#heading",
    "//evil.example/x",
  ]) {
    assert.deepEqual(linkTarget(href), { kind: "none" }, href);
  }
  assert.deepEqual(linkTarget(null), { kind: "none" });
});
