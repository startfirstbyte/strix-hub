// Locks what the permission card shows in each state. Run: npm test.
import assert from "node:assert/strict";
import { after, before, test } from "node:test";
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { createServer } from "vite";

let server, PermissionCard;
before(async () => {
  server = await createServer({
    configFile: false,
    optimizeDeps: { noDiscovery: true },
    server: { middlewareMode: true, watch: null, ws: false },
  });
  ({ default: PermissionCard } = await server.ssrLoadModule("/src/components/workspace/chat/PermissionCard.tsx"));
});
after(() => server?.close());

const request = {
  id: 1, member_id: 1, from: "Claude", role: null, provider: "claude", tool_name: "Bash", command: "npm test",
  rule: "Bash(npm test)", agy_rule: null, rules: [], dangerous: false, in_turn: false, once_only: false,
  already_allowed: [], status: "pending", note: null, created_at: 1, decided_at: null,
};
const card = (change) => renderToStaticMarkup(
  createElement(PermissionCard, { p: { ...request, ...change }, onDecide: async () => {} }),
);
const noRule = { rule: "", rules: [] };

test("explains why a request cannot be saved as a rule", () => {
  const messages = [
    "Strix blocks approval of risky provider actions.",
    "Approval applies to this action during the current turn.",
    "but you can allow this one run.",
    "can&#x27;t be matched by a rule safely",
    "Run it yourself in a terminal if you trust it.",
  ];
  const shown = (change) => {
    const html = card(change);
    assert.doesNotMatch(html, /class="field mono"/);
    return messages.filter((message) => html.includes(message)).map((message) => messages.indexOf(message));
  };
  assert.deepEqual(shown({ provider_approval: true, dangerous: true }), [0]);
  assert.deepEqual(shown({ ...noRule, provider_approval: true }), [1]);
  assert.deepEqual(shown({ ...noRule, in_turn: true }), [2]);
  assert.deepEqual(shown(noRule), [3, 4]);
  assert.deepEqual(shown({ provider: "antigravity", dangerous: true }), [4]);
});

test("shows one editable field for each rule with its notes", () => {
  const single = card({});
  assert.match(single, /class="field mono"[^>]*aria-label="Rule"/);
  assert.doesNotMatch(single, /type="checkbox"/);

  const many = card({
    provider: "antigravity",
    rules: [{ rule: "Bash(git status)", agy_rule: "command(git)" }, { rule: "Read(x)", agy_rule: null }],
    already_allowed: ["command(git)"],
    once_only: true,
  });
  assert.match(many, /Rules \(one per command/);
  assert.equal(many.match(/type="checkbox"/g).length, 2);
  assert.match(many, /Will be saved as <span class="mono">command\(git\)<\/span>/);
  assert.match(many, /Already allowed in this project/);
  assert.match(many, /can only be allowed once/);
});
