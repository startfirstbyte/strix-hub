import test from "node:test";
import assert from "node:assert/strict";
import { initialChoice, parseImport, planImport } from "./mcpImportModel.ts";

const parse = (mcpServers) => parseImport(JSON.stringify({ mcpServers }));
const local = { command: "codegraph", args: ["serve", "--mcp"], env: { TOKEN: "" } };

test("only local launch fields survive, including empty strings and prototype names", () => {
  const [item] = parse({ constructor: { ...local, autoApprove: true, disabled: false, other: 1 } });
  assert.deepEqual(item.ignored, ["autoApprove", "disabled", "other"]);
  assert.deepEqual(item.draft, { ...local, name: "constructor", shared: false });
  const [special] = parseImport('{"mcpServers":{"__proto__":{"command":"c","env":{"__proto__":"v"}}}}');
  assert.equal(special.draft.env.__proto__, "v");
});

test("reject invalid roots and skip remote and malformed entries", () => {
  for (const text of ["{", "null", "[]", "{}", '{"mcpServers":[]}', '{"mcpServers":{}}']) {
    assert.throws(() => parseImport(text));
  }
  for (const fields of [{ url: "" }, { httpUrl: "" }, { serverUrl: "" }, { type: "sse" },
    { command: " " }, { args: [1] }, { env: null }, { env: { strix_key: "" } }, { env: { A: 1 } }]) {
    assert.ok(parse({ a: { ...local, ...fields } })[0].reason);
  }
});

test("skip by default, rename invalid names, reject duplicates and require current replacement consent", () => {
  const servers = [{ name: "old", id: 2, trust: "trusted", digest: "a" }];
  const entries = parse({ old: local, strix: local });
  const choices = entries.map(({ source }) => initialChoice(source, servers));
  const plan = () => planImport(entries, choices, servers);
  assert.equal(choices[0].selected, false);
  assert.ok(plan()[1].error);
  choices[1].name = "new";
  assert.equal(plan()[1].draft.name, "new");
  choices[0] = { selected: true, name: "new" };
  assert.ok(plan().every((row) => !row.draft));
  choices[0] = { selected: true, name: "old", replaceDigest: "a" };
  assert.equal(plan()[0].replace, 2);
  servers[0].digest = "b";
  assert.equal(plan()[0].draft, undefined);
});

test("only replacement inherits the existing server's shared setting", () => {
  const servers = [{ name: "old", id: 2, trust: "trusted", digest: "a", shared: true }];
  const entries = parse({ old: local, fresh: local });
  const choices = [{ name: "old", selected: true, replaceDigest: "a" }, initialChoice("fresh", servers)];
  const [replacement, created] = planImport(entries, choices, servers);
  assert.equal(created.draft.shared, false);
  assert.equal(replacement.draft.shared, true);
  const [renamed] = planImport(entries, [{ name: "copy", selected: true }, choices[1]], servers);
  assert.equal(renamed.draft.shared, false);
});

test("each row names the first problem with its name, and only selected servers count as duplicates", () => {
  const servers = [{ name: "locked", id: 3, trust: "credential_store_unavailable", digest: "a" }];
  const entries = parse({ a: local, b: local, bad: { url: "" } });
  const errors = (choices) => planImport(entries, choices, servers).map((row) => row.error);
  const pick = (name, selected = true, replaceDigest) => ({ name, selected, replaceDigest });

  assert.deepEqual(errors([pick("locked", true, "a"), pick("gone", true, "z"), pick("c")]),
    ["Name in use. Skip or rename this entry.", "Server removed. Review the name again.", ""]);
  assert.match(errors([pick("No", true, "z"), pick("c"), pick("d")])[0], /^Rename using/);
  assert.deepEqual(errors([pick("same"), pick("same", false), pick("same")]), ["", "Duplicate name in the selection.", "Duplicate name in the selection."]);
  assert.deepEqual(errors([pick("same"), pick("same"), pick("c")]),
    ["Duplicate name in the selection.", "Duplicate name in the selection.", ""]);
  const [first] = planImport(entries, [pick("locked"), pick("b"), pick("c")], servers);
  assert.equal(first.target, undefined);
  assert.equal(first.draft, undefined);
});
