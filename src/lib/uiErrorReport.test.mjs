// Test for src/lib/uiErrorReport.ts. Run: npm test.
import { test } from "node:test";
import assert from "node:assert/strict";
import {
  createLimiter, createReporter, describeError, isBrowserNotice, MAX_MESSAGE_CHARS, MAX_REASON_CHARS,
  MAX_STACK_CHARS, redact, truncate,
} from "./uiErrorReport.ts";

test("redacts tokens, keys, data URLs and long secrets", () => {
  const hex = "0123456789abcdef".repeat(3);
  for (const secret of [
    "Bearer abc.def-123",
    `ah_${hex}`,
    "mk_Ab3dE5gH7j",
    "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxIn0.c2ln",
    "data:image/png;base64,iVBORw0KGgo=",
    'data:image/svg+xml,<svg width="1">private</svg>',
    hex,
    "dGhpcyBpcyBhIHNlY3JldCB2YWx1ZSAxMjM0NQ==",
    "c2VjcmV0MTIz/c2VjcmV0NDU2/c2VjcmV0Nzg5",
  ]) {
    const out = redact(`failed with ${secret}`);
    assert.match(out, /\[redacted\]/, secret);
    assert.ok(!out.includes(secret.replace(/^(Bearer |data:)/, "")), `${secret} left in ${out}`);
  }
});

test("redacts long quoted text and JSON parser input but keeps short names", () => {
  assert.equal(redact("reading 'map' of \"x\""), "reading 'map' of \"x\"");
  const body = "please deploy the billing service tonight";
  for (const quote of ['"', "'", "`"]) {
    assert.equal(redact(`got ${quote}${body}${quote}`), `got ${quote}[redacted]${quote}`);
  }
  assert.equal(redact(`"a" then "${body}"`), '"[redacted]"');
  assert.equal(
    redact(`Unexpected token 'h', "hi "Bob""... is not valid JSON`),
    `Unexpected token 'h', "[redacted]" is not valid JSON`,
  );
  assert.equal(redact("can't read the user's 'id'"), "can't read the user's 'id'");
});

test("does not trust quote pairs when a mark is stray or the text was cut", () => {
  const body = "please deploy the billing service tonight";
  for (const quote of ['"', "'", "`"]) {
    for (const text of [`5${quote} screen then ${quote}${body}${quote}`, `got ${quote}${body}`]) {
      assert.ok(!redact(text).includes(body), `${text} -> ${redact(text)}`);
    }
  }
  const frame = "\n    at send (http://tauri.localhost/assets/index.js:1:20)";
  assert.equal(redact(`got "${body}${frame}`), `got "[redacted]${frame}`);

  const long = `got "${"private words ".repeat(2000)}"`;
  for (const report of [describeError(long, "lobby"), describeError(new Error(long), "lobby")]) {
    assert.ok(!`${report.message}${report.stack}`.includes("private"), report.message);
  }
});

test("redacts every line of a data URL but keeps the stack frames", () => {
  const frame = "\n    at send (http://tauri.localhost/assets/index.js:1:20)";
  const svg = "data:image/svg+xml,<svg>\n<text>private</text></svg>";
  assert.equal(redact(`bad ${svg}${frame}`), `bad data:[redacted]${frame}`);
});

test("recognizes harmless browser notices", () => {
  assert.equal(isBrowserNotice("ResizeObserver loop completed with undelivered notifications."), true);
  assert.equal(isBrowserNotice("Uncaught TypeError: x is not a function"), false);
});

test("keeps stack frames readable", () => {
  const stack = [
    "    at Room (http://tauri.localhost/assets/index-Dk3jAb12.js:1:2345)",
    "    at useAttachments (http://localhost:1420/src/components/workspace/chat/useAttachments2.ts:10:5)",
  ].join("\n");
  assert.equal(redact(stack), stack);
});

test("describes errors, strings and other values without serializing objects", () => {
  const error = new TypeError(`bad ah_${"1".repeat(48)}`);
  const report = describeError(error, "room");
  assert.equal(report.message, "TypeError: bad [redacted]");
  assert.match(report.stack, /TypeError: bad \[redacted\]\n\s+at /);
  assert.equal(report.route, "room");

  assert.deepEqual(describeError("Hub not ready", "lobby"), { message: "Hub not ready", stack: "", route: "lobby" });
  for (const [value, type] of [[{ body: "private" }, "object"], [["private"], "array"], [null, "null"], [undefined, "undefined"], [7, "number"]]) {
    assert.equal(describeError(value, "lobby").message, `Non-Error value of type ${type}`);
  }
  const hostile = new Error("x");
  Object.defineProperty(hostile, "message", { get() { throw new Error("no"); } });
  assert.equal(describeError(hostile, "lobby").message, "Unreadable error value");
});

test("limits each field", () => {
  const error = new Error("word ".repeat(5000));
  const report = describeError(error, "lobby");
  assert.equal(report.message.length, MAX_MESSAGE_CHARS);
  assert.equal(report.stack.length, MAX_STACK_CHARS);
  assert.equal(describeError("word ".repeat(100), "lobby").message.length, MAX_REASON_CHARS);
  assert.equal(truncate("ab😀", 3), "ab");
});

test("limits copies of one error and all reports per window", () => {
  const allow = createLimiter({ perError: 2, total: 3, windowMs: 1000 });
  assert.deepEqual(["a", "a", "a", "b", "c"].map((key) => allow(key, 0)), [true, true, false, true, false]);
  assert.equal(allow("a", 999), false);
  assert.equal(allow("a", 1000), true);
});

test("a reporter drops repeats and swallows send failures", async () => {
  const sent = [];
  const report = createReporter((r) => { sent.push(r); return Promise.reject(new Error("offline")); }, () => "roles", () => 0);
  for (let i = 0; i < 10; i++) report("same");
  assert.equal(sent.length, 3);
  assert.equal(sent[0].route, "roles");

  const throwing = createReporter(() => { throw new Error("no bridge"); }, () => "lobby");
  assert.doesNotThrow(() => throwing("x"));
  // An unhandled rejection would fail this test.
  await new Promise((resolve) => setImmediate(resolve));
});
