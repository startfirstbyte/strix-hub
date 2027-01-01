// Test for the providerLogin.ts. Run: npm test.
import { test } from "node:test";
import assert from "node:assert/strict";
import { INITIAL_LOGIN, loginReducer as r, statusText } from "./providerLogin.ts";

const run = (...actions) => actions.reduce(r, INITIAL_LOGIN);

test("needs_code after submission reopens the code field", () => {
  const s = run({ type: "start" }, { type: "needs_code", optional: false }, { type: "submit" });
  assert.equal(s.phase.kind, "submitting");
  const again = r(s, { type: "needs_code", optional: false });
  assert.deepEqual(again.phase, { kind: "code", optional: false });
});

test("submit_failed returns to the code field with a notice", () => {
  const s = run({ type: "start" }, { type: "needs_code", optional: true }, { type: "submit" }, { type: "submit_failed", message: "x" });
  assert.deepEqual(s.phase, { kind: "code", optional: true });
  assert.equal(s.notice, "x");
});

test("ignores done after cancellation", () => {
  const s = run({ type: "start" }, { type: "cancel" }, { type: "done", success: true, message: "ok" });
  assert.equal(s.phase.kind, "error");
  assert.equal(s.phase.message, "Sign-in cancelled.");
});

test("done ends the active session and dismiss returns to idle", () => {
  const s = run({ type: "start" }, { type: "done", success: true, message: "ok" });
  assert.deepEqual(s.phase, { kind: "success", message: "ok" });
  assert.deepEqual(r(s, { type: "dismiss" }), INITIAL_LOGIN);
});

test("url opens the browser phase while preserving an active code phase", () => {
  assert.equal(run({ type: "start" }, { type: "url", url: "u" }).phase.kind, "browser");
  const s = run({ type: "start" }, { type: "needs_code", optional: true }, { type: "url", url: "u" });
  assert.equal(s.phase.kind, "code");
  assert.equal(s.url, "u");
});

test("statusText distinguishes optional and required codes", () => {
  const opt = run({ type: "start" }, { type: "needs_code", optional: true });
  const req = run({ type: "start" }, { type: "needs_code", optional: false });
  assert.match(statusText("claude", opt), /If it shows a code/);
  assert.match(statusText("antigravity", req), /Paste the authorization code/);
});

const ACTIVE = [
  { type: "needs_code", optional: true },
  { type: "needs_input" },
  { type: "done", success: true, message: "late" },
];

test("events of the CLI are ignored before a session starts and after it ends", () => {
  const ended = run({ type: "start" }, { type: "done", success: false, message: "no" });
  assert.deepEqual(ended.phase, { kind: "error", message: "no" });
  for (const state of [INITIAL_LOGIN, ended]) {
    for (const action of ACTIVE) assert.equal(r(state, action), state, action.type);
  }
});

test("needs_input asks for the terminal from any running phase", () => {
  const s = run({ type: "start" }, { type: "needs_code", optional: false }, { type: "submit" }, { type: "needs_input" });
  assert.deepEqual(s.phase, { kind: "prompt" });
});

test("output keeps the last 8000 characters", () => {
  const s = run({ type: "start" }, { type: "output", text: "a".repeat(7999) }, { type: "output", text: "bc" });
  assert.equal(s.logs.length, 8000);
  assert.ok(s.logs.endsWith("abc"));
});

test("submit does nothing outside the code field and clears the notice inside it", () => {
  const starting = run({ type: "start" });
  assert.equal(r(starting, { type: "submit" }), starting);
  const s = run({ type: "start" }, { type: "needs_code", optional: true }, { type: "notice", message: "n" }, { type: "submit" });
  assert.equal(s.notice, null);
  assert.deepEqual(s.phase, { kind: "submitting", optional: true });
});

test("a late submit failure or a notice keeps the phase", () => {
  const prompt = run({ type: "start" }, { type: "needs_input" });
  for (const type of ["submit_failed", "notice"]) {
    const next = r(prompt, { type, message: "m" });
    assert.deepEqual([next.phase, next.notice], [{ kind: "prompt" }, "m"], type);
  }
});

test("start drops the url, logs and notice of the last attempt", () => {
  const s = run({ type: "start" }, { type: "url", url: "u" }, { type: "output", text: "o" }, { type: "notice", message: "n" },
    { type: "cancel" }, { type: "start" });
  assert.deepEqual(s, { phase: { kind: "starting" }, url: null, logs: "", notice: null });
});

test("statusText names every phase", () => {
  const at = (phase, provider = "claude") => statusText(provider, { ...INITIAL_LOGIN, phase });
  assert.equal(at({ kind: "idle" }), "");
  assert.equal(at({ kind: "starting" }), "Starting sign-in session…");
  assert.equal(at({ kind: "starting" }, "codex"), "Waiting for Codex to provide a sign-in link…");
  assert.equal(at({ kind: "browser" }), "Continue in your browser to finish signing in.");
  assert.equal(at({ kind: "submitting", optional: false }), "Completing sign-in…");
  assert.match(at({ kind: "prompt" }), /terminal below/);
  assert.equal(at({ kind: "success", message: "Signed in" }), "Signed in");
  assert.equal(at({ kind: "error", message: "Failed" }), "Failed");
});
