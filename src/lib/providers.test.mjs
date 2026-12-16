import assert from "node:assert/strict";
import test from "node:test";
import { noProviderConnected } from "./providers.ts";

test("no provider is connected when each is missing or signed out", () => {
  assert.equal(noProviderConnected([]), true);
  assert.equal(noProviderConnected([{ path: null, logged_in: null }, { path: "/bin/codex", logged_in: false }]), true);
});

test("one installed provider with a known or unknown sign-in counts as connected", () => {
  assert.equal(noProviderConnected([{ path: "/bin/claude", logged_in: true }]), false);
  assert.equal(noProviderConnected([{ path: "/bin/claude", logged_in: null }]), false);
});
