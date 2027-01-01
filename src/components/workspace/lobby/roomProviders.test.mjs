import assert from "node:assert/strict";
import test from "node:test";
import { resolveRoomProviders } from "./roomProviders.ts";

const labels = [{ id: 1, writes_code: false }, { id: 2, writes_code: true }, { id: 3, writes_code: false }];
const cli = (path = "/bin/x", logged_in = true) => ({ path, logged_in, models: [] });
const def = (provider, enabled, master, label_ids) => ({ provider, enabled, master, label_ids, model: null, effort: null });

test("a room opens with the last team, minus providers that are no longer connected", () => {
  const defaults = { from_room: null, providers: [def("claude", true, true, [1, 2]), def("codex", true, false, [3]), def("antigravity", false, false, [])] };
  const clis = { claude: cli(), codex: cli("/bin/codex", false), antigravity: cli() };
  const rows = resolveRoomProviders(defaults, clis, labels);
  assert.deepEqual(rows.map((r) => [r.provider, r.master, r.label_ids]), [["claude", true, [1, 2]]]);
});

test("with no usable team every connected provider joins, the Master takes every label", () => {
  const defaults = { from_room: null, providers: [def("claude", true, true, [1]), def("codex", false, false, [])] };
  const clis = { claude: cli(null), codex: cli(), antigravity: undefined };
  const rows = resolveRoomProviders(defaults, clis, labels);
  assert.deepEqual(rows.map((r) => [r.provider, r.master, r.label_ids]), [["codex", true, [1, 2, 3]]]);

  const both = resolveRoomProviders({ from_room: null, providers: [] }, { claude: cli(), codex: cli(), antigravity: undefined }, labels);
  assert.deepEqual(both.map((r) => [r.provider, r.master, r.label_ids]), [["claude", true, [1, 2, 3]], ["codex", false, [1, 3]]]);
});

test("saved labels that no longer exist are dropped", () => {
  const defaults = { from_room: null, providers: [def("claude", true, true, [2, 99])] };
  const rows = resolveRoomProviders(defaults, { claude: cli(), codex: undefined, antigravity: undefined }, labels);
  assert.deepEqual(rows[0].label_ids, [2]);
});

test("a team with no Code writer gives the Master the Code labels and keeps the rest", () => {
  const defaults = { from_room: null, providers: [def("claude", true, true, [1]), def("codex", true, false, [3])] };
  const rows = resolveRoomProviders(defaults, { claude: cli(), codex: cli(), antigravity: undefined }, labels);
  assert.deepEqual(rows.find((r) => r.master).label_ids, [1, 2]);
  assert.deepEqual(rows.find((r) => !r.master).label_ids, [3]);
});

test("nothing connected gives no providers", () => {
  const defaults = { from_room: null, providers: [def("claude", true, true, [2])] };
  assert.deepEqual(resolveRoomProviders(defaults, { claude: undefined, codex: undefined, antigravity: undefined }, labels), []);
});

test("a choice picks the members and the Master, within what is connected", () => {
  const defaults = { from_room: null, providers: [def("claude", true, true, [1, 2]), def("codex", false, false, [])] };
  const clis = { claude: cli(), codex: cli(), antigravity: undefined };
  const pick = (providers, master) =>
    resolveRoomProviders(defaults, clis, labels, { providers, master }).map((r) => [r.provider, r.master, r.label_ids]);

  assert.deepEqual(pick([], "claude"), []);
  assert.deepEqual(pick(["antigravity"], null), [], "a provider that is not connected cannot join");
  assert.deepEqual(pick(["claude", "codex"], "codex"), [["claude", false, [1, 2]], ["codex", true, [1, 3]]]);
  assert.deepEqual(pick(["claude", "codex"], null), [["claude", true, [1, 2]], ["codex", false, [1, 3]]]);
  assert.deepEqual(pick(["codex"], "claude"), [["codex", true, [1, 2, 3]]], "a lone member takes every label");
});

test("a chosen team still has a Code writer", () => {
  const defaults = { from_room: null, providers: [def("claude", true, true, [2]), def("codex", true, false, [3])] };
  const rows = resolveRoomProviders(defaults, { claude: cli(), codex: cli(), antigravity: undefined }, labels, { providers: ["codex"], master: null });
  assert.deepEqual(rows.map((r) => [r.provider, r.master, r.label_ids]), [["codex", true, [3, 2]]]);
});

test("a saved model or effort is kept as saved, and a provider without one gets its starting model", () => {
  const providers = [
    { ...def("claude", true, true, [2]), model: "opus" },
    { ...def("codex", true, false, [1]), effort: "low" },
    def("antigravity", true, false, [1]),
  ];
  const rows = resolveRoomProviders({ from_room: null, providers }, { claude: cli(), codex: cli(), antigravity: cli() }, labels);
  const picked = Object.fromEntries(rows.map((r) => [r.provider, [r.model, r.effort]]));
  assert.deepEqual(picked, { claude: ["opus", null], codex: [null, "low"], antigravity: ["gemini-4-neon-medium", null] });
});
