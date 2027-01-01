import assert from "node:assert/strict";
import { test } from "node:test";
import {
  commandLine,
  draftFrom,
  formValues,
  listedTools,
  processLines,
  selectedProject,
  serverStateText,
  serverTone,
  testProjects,
  toolRule,
  toolTotals,
} from "./mcpServerModel.ts";

const server = (over = {}) => ({
  id: 1, name: "codegraph", trust: "trusted", command: "codegraph", args: ["serve", "--mcp"],
  env_names: [], shared: false, enabled: true, revision: 2, policies: {}, tools: null,
  tool_fingerprints: {}, digest: "d", status: [], ...over,
});

const saved = (policy, read_only, fingerprint = "old") => ({ policy, read_only, fingerprint });

test("a tool without a saved rule is Ask and not read-only, also when named like an object member", () => {
  for (const tool of ["explore", "constructor", "toString"]) {
    assert.deepEqual(toolRule(server(), tool), { policy: "ask", readOnly: false, changed: false });
  }
});

test("a saved rule applies to its definition; a changed definition keeps only Block", () => {
  const same = server({ policies: { t: saved("allow", true) }, tool_fingerprints: { t: "old" } });
  assert.deepEqual(toolRule(same, "t"), { policy: "allow", readOnly: true, changed: false });
  for (const policy of ["allow", "ask"]) {
    const changed = server({ policies: { t: saved(policy, true) }, tool_fingerprints: { t: "new" } });
    assert.deepEqual(toolRule(changed, "t"), { policy: "ask", readOnly: false, changed: true });
  }
  const blocked = server({ policies: { t: saved("block", false) }, tool_fingerprints: { t: "new" } });
  assert.deepEqual(toolRule(blocked, "t"), { policy: "block", readOnly: false, changed: false });
});

test("tools are listed once per name", () => {
  assert.equal(listedTools(server()), null);
  assert.deepEqual(listedTools(server({ tools: [{ name: "a" }, { name: "a" }, { name: "b" }] })).map((t) => t.name), ["a", "b"]);
});

test("state text names the trust problem first, then Off, then the live status", () => {
  const status = (state, folder = "/p", last_error = null) => ({ state, folder, last_error });
  assert.equal(serverStateText({ id: 1, name: null, trust: "invalid", status: [] }), "Invalid");
  assert.equal(serverStateText(server({ trust: "needs_confirmation", enabled: false })), "Needs confirmation");
  assert.equal(serverStateText(server({ trust: "credential_store_unavailable" })), "Credential store unavailable");
  assert.equal(serverStateText(server({ enabled: false, status: [status("connected")] })), "Off");
  assert.equal(serverStateText(server()), "On. Starts when an agent uses it.");
  assert.equal(serverStateText(server({ status: [status("stopped")] })), "On. Starts when an agent uses it.");
  assert.equal(serverStateText(server({ status: [status("starting")] })), "Starting");
  assert.equal(serverStateText(server({ status: [status("connected"), status("failed", "/q", "gone")] })), "Failed");
  assert.deepEqual(processLines(server({ status: [status("stopped"), status("failed", "/q", "gone")] })), [
    { folder: "/q", text: "Failed in /q", error: "gone" },
  ]);
});

test("the status dot follows the same priority as the state text", () => {
  const status = (state) => ({ state, folder: "/p", last_error: null });
  assert.equal(serverTone({ id: 1, name: null, trust: "invalid", status: [] }), "err");
  assert.equal(serverTone(server({ trust: "needs_confirmation" })), "warn");
  assert.equal(serverTone(server({ enabled: false, status: [status("connected")] })), "idle");
  assert.equal(serverTone(server()), "idle");
  assert.equal(serverTone(server({ status: [status("connected")] })), "ok");
  assert.equal(serverTone(server({ status: [status("connected"), status("failed")] })), "err");
});

test("tool totals count each name once and follow the effective rules", () => {
  assert.equal(toolTotals(server()), null);
  assert.deepEqual(toolTotals(server({
    tools: [{ name: "a" }, { name: "a" }, { name: "b" }],
    tool_fingerprints: { a: "old", b: "new" },
    policies: { a: saved("allow", true), b: saved("allow", true) },
  })), { total: 2, readOnly: 1, changed: 1 });
});

test("the command line quotes parts whose boundaries would be hidden", () => {
  assert.equal(commandLine("npx", ["-y", "a b", "", 'say "x"']), 'npx -y "a b" "" "say \\"x\\""');
});

test("a new server's draft takes one argument per line exactly and drops empty lines", () => {
  const form = { ...formValues(), name: "files", command: " npx ", argsText: "-y\n\n my folder \n", shared: true,
    env: [{ key: 0, name: "API_KEY", value: "k" }, { key: 1, name: "", value: "" }] };
  assert.deepEqual(draftFrom(form), {
    draft: { name: "files", command: "npx", args: ["-y", " my folder "], shared: true, env: { API_KEY: "k" } },
    errors: {},
  });
});

test("an edit keeps a saved value with null and needs a value for a new or renamed variable", () => {
  const current = server({ env_names: ["KEY", "OTHER"] });
  const form = formValues(current);
  assert.deepEqual(draftFrom(form, current).draft.env, { KEY: null, OTHER: null });
  form.env[1] = { ...form.env[1], value: "next" };
  assert.deepEqual(draftFrom(form, current).draft.env, { KEY: null, OTHER: "next" });
  form.env[0] = { ...form.env[0], name: "RENAMED" };
  assert.equal(draftFrom(form, current).errors.env, "Enter a value for RENAMED.");
});

test("untouched arguments are sent as saved, so a line cannot split them and reset the tool rules", () => {
  const current = server({ args: ["a\nb", ""] });
  assert.deepEqual(draftFrom(formValues(current), current).draft.args, ["a\nb", ""]);
  assert.deepEqual(draftFrom({ ...formValues(current), argsText: "a" }, current).draft.args, ["a"]);
});

test("an untouched command is sent as saved, so editing the name keeps the program path", () => {
  const current = server({ command: " /opt/my tool " });
  assert.equal(draftFrom({ ...formValues(current), name: "renamed" }, current).draft.command, " /opt/my tool ");
  assert.equal(draftFrom({ ...formValues(current), command: " npx " }, current).draft.command, "npx");
});

test("names and variables the Hub refuses are reported before sending", () => {
  const form = { ...formValues(), command: "c" };
  for (const name of ["", "strix", "Code", "a".repeat(33), "a b"]) {
    assert.ok(draftFrom({ ...form, name }).errors.name, name);
  }
  assert.ok(draftFrom({ ...form, name: "ok", command: "  " }).errors.command);
  for (const name of ["1A", "A-B", "strix_token", ""]) {
    assert.ok(draftFrom({ ...form, name: "ok", env: [{ key: 0, name, value: "v" }] }).errors.env, name);
  }
  const twice = [{ key: 0, name: "A", value: "1" }, { key: 1, name: "A", value: "2" }];
  assert.match(draftFrom({ ...form, name: "ok", env: twice }).errors.env, /more than once/);
});

const room = (code, project_id, over = {}) => ({
  code, project_id, project: `p${project_id}`, folder: `/p${project_id}`, folder_missing: false, ...over,
});

test("projects follow the room list once each and leave out rooms without a usable folder", () => {
  const rooms = [room("a", 2), room("b", 1), room("c", 2), room("d", null, { folder: null }),
    room("e", 3, { folder_missing: true })];
  assert.deepEqual(testProjects(rooms), [
    { id: 2, name: "p2", folder: "/p2" },
    { id: 1, name: "p1", folder: "/p1" },
  ]);
});

test("the test project defaults to the last viewed room's, unless the user picked another", () => {
  const rooms = [room("a", 2), room("b", 1)];
  const projects = testProjects(rooms);
  assert.equal(selectedProject(projects, rooms, null, "b").id, 1);
  assert.equal(selectedProject(projects, rooms, 2, "b").id, 2);
  assert.equal(selectedProject(projects, rooms, 9, null).id, 2);
  assert.equal(selectedProject([], [], null, "b"), null);
});

test("the first variable problem is the one reported, and every named row is still in the draft", () => {
  const env = [{ key: 0, name: "A", value: "" }, { key: 1, name: "1B", value: "v" }];
  const { draft, errors } = draftFrom({ ...formValues(), name: "ok", command: "c", env });
  assert.deepEqual(errors, { env: "Enter a value for A." });
  assert.deepEqual(draft.env, { A: "", "1B": "v" });
});
