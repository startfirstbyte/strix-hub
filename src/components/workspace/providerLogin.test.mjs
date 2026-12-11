// Test for the providerLogin.ts. Run: npm test.
import { test } from "node:test";
import assert from "node:assert/strict";
import { INITIAL_LOGIN, loginReducer as r, statusText } from "./providerLogin.ts";

const run = (...actions) => actions.reduce(r, INITIAL_LOGIN);

test("needs_code sau submit mở lại ô nhập", () => {
  const s = run({ type: "start" }, { type: "needs_code", optional: false }, { type: "submit" });
  assert.equal(s.phase.kind, "submitting");
  const again = r(s, { type: "needs_code", optional: false });
  assert.deepEqual(again.phase, { kind: "code", optional: false });
});

test("submit_failed quay về ô nhập kèm notice", () => {
  const s = run({ type: "start" }, { type: "needs_code", optional: true }, { type: "submit" }, { type: "submit_failed", message: "x" });
  assert.deepEqual(s.phase, { kind: "code", optional: true });
  assert.equal(s.notice, "x");
});

test("done bị bỏ qua sau cancel", () => {
  const s = run({ type: "start" }, { type: "cancel" }, { type: "done", success: true, message: "ok" });
  assert.equal(s.phase.kind, "error");
  assert.equal(s.phase.message, "Sign-in cancelled.");
});

test("done kết thúc phiên đang chạy; dismiss về idle", () => {
  const s = run({ type: "start" }, { type: "done", success: true, message: "ok" });
  assert.deepEqual(s.phase, { kind: "success", message: "ok" });
  assert.deepEqual(r(s, { type: "dismiss" }), INITIAL_LOGIN);
});

test("url chuyển starting sang browser, giữ phase code", () => {
  assert.equal(run({ type: "start" }, { type: "url", url: "u" }).phase.kind, "browser");
  const s = run({ type: "start" }, { type: "needs_code", optional: true }, { type: "url", url: "u" });
  assert.equal(s.phase.kind, "code");
  assert.equal(s.url, "u");
});

test("statusText cho code tuỳ chọn và bắt buộc", () => {
  const opt = run({ type: "start" }, { type: "needs_code", optional: true });
  const req = run({ type: "start" }, { type: "needs_code", optional: false });
  assert.match(statusText("claude", opt), /If it shows a code/);
  assert.match(statusText("antigravity", req), /Paste the authorization code/);
});
