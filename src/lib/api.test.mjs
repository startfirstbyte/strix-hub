// Locks the `hub` adapter: every method and the exact Tauri command and payload it sends.
import assert from "node:assert/strict";
import { test } from "node:test";
import { mockIPC } from "@tauri-apps/api/mocks";
import { hub } from "./api.ts";

const get = (path) => ["api", { method: "GET", path, body: null }];
const post = (path, body = null) => ["api", { method: "POST", path, body }];
const del = (path) => ["api", { method: "DELETE", path, body: null }];

/** One entry per `hub` method: arguments, then the command it must invoke. */
const CALLS = {
  logUiError: [[{ source: "window" }], ["log_ui_error", { source: "window" }]],
  rooms: [[], get("/rooms")],
  labels: [[], get("/labels")],
  createLabel: [["n"], post("/labels", { name: "n" })],
  roomDefaults: [[], get("/room-defaults")],
  createLabelsRoom: [["f", []], post("/rooms", { folder: "f", providers: [], worktree: false })],
  folderWorktree: [["a b"], get("/folders/worktree?path=a%20b")],
  launchLabelsAgent: [["a b", "claude", [1], null, "low"], post("/rooms/a%20b/agents", { provider: "claude", label_ids: [1], model: null, effort: "low" })],
  updateMemberLabels: [[2, [1], null], post("/members/2/labels", { label_ids: [1], model: null })],
  setMaster: [["c", 2], post("/rooms/c/master", { member_id: 2 })],
  room: [["a/b"], get("/rooms/a%2Fb")],
  setPermissionMode: [["c", "full_access", { confirmFullAccess: true }], post("/rooms/c/permission-mode", { permission_mode: "full_access", confirm_full_access: true })],
  clearFullAccess: [["c"], del("/rooms/c/permission-mode")],
  applyPermissionMode: [["a b"], post("/rooms/a%20b/permission-mode/apply")],
  roomUsage: [["a/b"], get("/rooms/a%2Fb/usage")],
  setPinned: [["c", false], post("/rooms/c/pin", { pinned: false })],
  renameRoom: [["c", "n"], post("/rooms/c/name", { name: "n" })],
  deleteRoom: [["c"], del("/rooms/c")],
  updateProject: [[4, { name: "n" }], post("/projects/4", { name: "n" })],
  deleteProject: [[4], del("/projects/4")],
  messages: [["c", 0], get("/rooms/c/messages?after=0")],
  say: [["c", "t"], post("/rooms/c/messages", { text: "t", attachment_ids: [] })],
  files: [["c"], get("/rooms/c/files")],
  projectFiles: [["a/b", "src/api", "đăng nhập", true], get("/rooms/a%2Fb/project-files?dir=src%2Fapi&q=%C4%91%C4%83ng+nh%E1%BA%ADp&ignored=1")],
  linkFile: [["c", ".env", true], post("/rooms/c/files/link", { path: ".env", confirm_sensitive: true })],
  uploadFile: [["c", "n", "m", "d"], post("/rooms/c/files", { name: "n", mime: "m", data_base64: "d" })],
  deleteFile: [["c", 3], del("/rooms/c/files/3")],
  env: [["c"], get("/rooms/c/env")],
  refreshEnv: [["c"], post("/rooms/c/env/refresh")],
  linkPr: [["c", "#1"], post("/rooms/c/prs", { pr: "#1" })],
  canvas: [["c"], get("/rooms/c/canvas")],
  canvasComment: [["c", "p", "f", "t", "s"], post("/rooms/c/canvas/comments", { page: "p", file: "f", text: "t", selector: "s" })],
  remove: [[2], post("/members/2/remove")],
  tasks: [["c"], get("/rooms/c/tasks")],
  taskAction: [[5, "retry"], post("/tasks/5", { action: "retry" })],
  permissions: [["c"], get("/rooms/c/permissions")],
  decidePermission: [[6, "once", "r", "n"], post("/permissions/6", { decision: "once", rule: "r", note: "n" })],
  permissionRules: [[7], get("/projects/7/permission-rules")],
  revokePermissionRule: [[8], del("/permission-rules/8")],
  startLogin: [["codex", 9], ["start_login", { provider: "codex", session: 9 }]],
  sendLoginInput: [["codex", "i"], ["send_login_input", { provider: "codex", input: "i" }]],
  cancelLogin: [["codex"], ["cancel_login", { provider: "codex" }]],
  providers: [[true], get("/providers?refresh=1")],
  refreshProvider: [["codex"], post("/providers/codex/refresh")],
  providerUsage: [["codex", true], get("/providers/codex/usage?refresh=1")],
  restart: [[2], post("/members/2/restart")],
  resume: [[2], post("/members/2/resume")],
  sendNow: [[2, 9], post("/members/2/answer", { message_id: 9 })],
  skills: [[true], get("/skills?archived=true")],
  skill: [[2], get("/skills/2")],
  skillRevision: [[2, 3], get("/skills/2/revisions/3")],
  skillDocument: [[2, 3, 7], get("/skills/2/revisions/3/documents/7")],
  skillScript: [[2, 3, 8], get("/skills/2/revisions/3/scripts/8")],
  createSkill: [[{ name: "n", description: "d", instructions: "i", documents: [{ name: "a.md", content: "hi" }], scripts: [{ name: "run.sh", content: "echo hi" }] }], post("/skills", { name: "n", description: "d", instructions: "i", documents: [{ name: "a.md", content: "hi" }], scripts: [{ name: "run.sh", content: "echo hi" }] })],
  editSkill: [[2, { name: "n", description: "d", instructions: "i", documents: [{ name: "a.md", content: "hi" }], scripts: [{ name: "run.sh", content: "echo hi" }] }, 10], post("/skills/2", { name: "n", description: "d", instructions: "i", documents: [{ name: "a.md", content: "hi" }], scripts: [{ name: "run.sh", content: "echo hi" }], base_revision_id: 10 })],
  archiveSkill: [[2], post("/skills/2/archive", {})],
  restoreSkill: [[2], post("/skills/2/restore", {})],
  setSkillEnabled: [[2, true], post("/skills/2/enabled", { enabled: true })],
  skillScriptTrusts: [[2], get("/skills/2/script-trusts")],
  revokeSkillScriptTrust: [[7], del("/skill-script-trusts/7")],
  mcpServers: [[], get("/mcp-servers")],
  createMcpServer: [[{ name: "n", command: "c", args: ["a b"], shared: false, env: { KEY: "v" } }], post("/mcp-servers", { name: "n", command: "c", args: ["a b"], shared: false, env: { KEY: "v" } })],
  updateMcpServer: [[2, { name: "n", command: "c", args: [], shared: true, env: { KEY: null } }], post("/mcp-servers/2", { name: "n", command: "c", args: [], shared: true, env: { KEY: null } })],
  deleteMcpServer: [[2], del("/mcp-servers/2")],
  mcpServerProposals: [[], get("/mcp-server-proposals")],
  dismissMcpServerProposal: [[3], del("/mcp-server-proposals/3")],
  setMcpServerEnabled: [[2, false], post("/mcp-servers/2/enabled", { enabled: false })],
  confirmMcpServer: [[2, "d"], post("/mcp-servers/2/confirm", { digest: "d" })],
  setMcpToolPolicy: [[2, { revision: 0, tool: "t", fingerprint: "f", policy: "allow", read_only: false }], post("/mcp-servers/2/policy", { revision: 0, tool: "t", fingerprint: "f", policy: "allow", read_only: false })],
  mcpServerErrorOutput: [[2], post("/mcp-servers/2/error-output", {})],
  testMcpServer: [[2, 4], post("/mcp-servers/2/test", { project: 4 })],
  file: [[3], ["api_file", { path: "/files/3" }]],
  localFile: [["p"], ["read_local_file", { path: "p" }]],
};

test("hub exposes the same methods and sends the same commands", async (t) => {
  globalThis.window = {};
  t.after(() => delete globalThis.window);
  let sent;
  mockIPC((command, args) => {
    sent = [command, args];
    return [];
  });

  assert.deepEqual(Object.keys(hub).sort(), Object.keys(CALLS).sort());
  for (const [name, [args, expected]] of Object.entries(CALLS)) {
    await hub[name](...args);
    assert.deepEqual(sent, expected, name);
  }

  await hub.roomDefaults("general");
  assert.deepEqual(sent, get("/room-defaults?scope=general"));

  await hub.createLabelsRoom(null, [], false);
  assert.deepEqual(sent, post("/rooms", { folder: null, providers: [], worktree: false }));
});
