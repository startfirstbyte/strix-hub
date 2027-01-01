// Locks what the permission card shows in each state. Run: npm test.
import assert from "node:assert/strict";
import { after, before, test } from "node:test";
import { parseHTML } from "linkedom";
import { act, createElement } from "react";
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
  id: 1, member_id: 1, from: "Claude", provider: "claude", tool_name: "Bash", command: "npm test",
  rule: "Bash(npm test)", agy_rule: null, rules: [], dangerous: false, in_turn: false, once_only: false,
  already_allowed: [], script_trust: false, status: "pending", note: null, created_at: 1, decided_at: null,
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

test("a skill script run shows its full text and offers no rule or Always allow", () => {
  const script = "Skill #4 Deploy, revision 2\nScript check.sh (sh), 3 KB, SHA-256 abc\nStrix runs the stored script with sh in /repo. The provider sandbox does not apply.\n\n#!/bin/sh\necho \"line 1\"\necho \"line 20\"";
  const html = card({
    tool_name: "SkillScript", command: script, rule: "", rules: [], provider_approval: true, in_turn: true,
  });
  assert.match(html, /<b>Run skill script<\/b>/);
  assert.doesNotMatch(html, /needs permission to run/);
  assert.match(html, /Skill #4 Deploy, revision 2/);
  assert.match(html, /echo &quot;line 20&quot;/);
  assert.match(html, /Read the whole script above/);
  assert.match(html, />Allow once</);
  assert.match(html, />Deny</);
  assert.doesNotMatch(html, /Always allow/);
  assert.doesNotMatch(html, /class="field mono"/);

  // Even a card that carries a rule never offers one for a script run.
  const withRule = card({ tool_name: "SkillScript", command: script, provider_approval: true, in_turn: true });
  assert.doesNotMatch(withRule, /Always allow/);
  assert.doesNotMatch(withRule, /class="field mono"/);
});

test("an MCP call shows its arguments and offers only Allow once and Deny", () => {
  const html = card({
    tool_name: "McpTool", command: "blender: execute_code\n{\n  \"code\": \"rm -rf build\"\n}", rule: "", rules: [],
    reason: "Call an MCP tool. The server runs outside the agent sandbox with your desktop access.",
    provider_approval: true, in_turn: true,
  });
  assert.match(html, /<b>Call MCP tool<\/b>/);
  assert.match(html, /blender: execute_code/);
  assert.match(html, /rm -rf build/);
  assert.match(html, /outside the agent sandbox/);
  assert.match(html, />Allow once</);
  assert.match(html, />Deny</);
  assert.doesNotMatch(html, /Always allow|Risky command|class="field mono"/);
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

const scriptCard = { tool_name: "SkillScript", command: "#!/bin/sh\necho hi", provider_approval: true, in_turn: true };
const buttons = (html) => Array.from(html.matchAll(/<button[^>]*>([^<]*)<\/button>/g), (match) => match[1]);

test("offers Always allow only where the Hub trusts the script or saves a rule", () => {
  const trusted = card({ ...scriptCard, ...noRule, script_trust: true });
  assert.deepEqual(buttons(trusted), ["Allow once", "Always allow this script", "Deny"]);
  assert.match(trusted, /doesn&#x27;t cover project files or commands the script calls/);

  const once = card({ ...scriptCard, ...noRule });
  assert.deepEqual(buttons(once), ["Allow once", "Deny"]);
  assert.match(once, /This approval covers one run\./);

  assert.deepEqual(buttons(card({ ...scriptCard, ...noRule, dangerous: true })), ["Deny"]);
  assert.deepEqual(buttons(card({})), ["Allow once", "Always allow in this project", "Deny"]);
});

test("a request to save a skill script offers Save script or Deny and says nothing runs", () => {
  const add = {
    tool_name: "SkillScriptAdd", command: "Add script check.sh in skill #4 Deploy\n\necho hi",
    provider_approval: true, in_turn: true,
  };
  const html = card({ ...add, ...noRule });
  assert.match(html, /<b>Save skill script<\/b>/);
  assert.deepEqual(buttons(html), ["Save script", "Deny"]);
  assert.match(html, /doesn&#x27;t run it/);
  assert.doesNotMatch(html, /class="field mono"/);

  // Even a card that carries a rule never offers one.
  const withRule = card(add);
  assert.deepEqual(buttons(withRule), ["Save script", "Deny"]);
  assert.doesNotMatch(withRule, /class="field mono"/);

  assert.deepEqual(buttons(card({ ...add, ...noRule, dangerous: true })), ["Deny"]);
});

test("a request to change a skill shows the whole change and offers only Allow once and Deny", () => {
  const edit = {
    tool_name: "SkillEdit",
    command: "Change the instructions of skill #4 Deploy\nRevision 2, skill is on. Documents and scripts stay as they are.\n\nInstructions:\nChanged part, from line 1 (- current, + new):\n- rm -rf build\n+ Ask first.\n",
    provider_approval: true, in_turn: true,
  };
  const html = card({ ...edit, ...noRule });
  assert.match(html, /<b>Save skill changes<\/b>/);
  assert.doesNotMatch(html, /needs permission to run|Risky command/);
  assert.match(html, /- rm -rf build\n\+ Ask first\./);
  assert.match(html, /saves exactly these changes/);
  assert.deepEqual(buttons(html), ["Allow once", "Deny"]);

  // Even a card that carries a rule never offers one.
  const withRule = card(edit);
  assert.deepEqual(buttons(withRule), ["Allow once", "Deny"]);
  assert.doesNotMatch(withRule, /class="field mono"/);
});

test("Always allow this script answers \"always\" without a rule", async (t) => {
  const { window, document } = parseHTML("<html><body><div id='root'></div></body></html>");
  // React picks its input event support when it loads, so this comes before the first import.
  document.oninput = null;
  const previous = new Map();
  for (const [name, value] of Object.entries({ window, document, IS_REACT_ACT_ENVIRONMENT: true })) {
    previous.set(name, Object.getOwnPropertyDescriptor(globalThis, name));
    Object.defineProperty(globalThis, name, { configurable: true, writable: true, value });
  }
  const { createRoot } = await import("react-dom/client");
  const root = createRoot(document.getElementById("root"));
  t.after(async () => {
    await act(async () => root.unmount());
    for (const [name, descriptor] of previous) {
      if (descriptor) Object.defineProperty(globalThis, name, descriptor);
      else delete globalThis[name];
    }
  });

  const decided = [];
  await act(async () => root.render(createElement(PermissionCard, {
    p: { ...request, ...scriptCard, script_trust: true },
    onDecide: async (...args) => { decided.push(args); },
  })));
  const always = Array.from(document.querySelectorAll("button"))
    .find((item) => item.textContent === "Always allow this script");
  await act(async () => always.dispatchEvent(new window.Event("click", { bubbles: true })));

  assert.deepEqual(decided, [[1, "always", undefined, undefined]]);
});

/** Mount the card with an `onDecide` that records its arguments and stays pending until settled. */
async function mountCard(t, change) {
  const { window, document } = parseHTML("<html><body><div id='root'></div></body></html>");
  document.oninput = null;
  const previous = new Map();
  for (const [name, value] of Object.entries({ window, document, IS_REACT_ACT_ENVIRONMENT: true })) {
    previous.set(name, Object.getOwnPropertyDescriptor(globalThis, name));
    Object.defineProperty(globalThis, name, { configurable: true, writable: true, value });
  }
  const { createRoot } = await import("react-dom/client");
  const root = createRoot(document.getElementById("root"));
  t.after(async () => {
    await act(async () => root.unmount());
    for (const [name, descriptor] of previous) {
      if (descriptor) Object.defineProperty(globalThis, name, descriptor);
      else delete globalThis[name];
    }
  });
  const decided = [];
  let settle;
  await act(async () => root.render(createElement(PermissionCard, {
    p: { ...request, ...change },
    onDecide: (...args) => {
      decided.push(args);
      settle = Promise.withResolvers();
      return settle.promise;
    },
  })));
  const button = (name) => Array.from(document.querySelectorAll("button")).find((item) => item.textContent === name);
  const click = (element) => act(async () => element.dispatchEvent(new window.Event("click", { bubbles: true })));
  const type = async (element, value) => {
    element.type = element.getAttribute("type") || "text";
    Object.getOwnPropertyDescriptor(Object.getPrototypeOf(element), "value").set.call(element, value);
    await act(async () => element.dispatchEvent(new window.Event("input", { bubbles: true })));
  };
  const tick = async (element, checked) => {
    element.type = "checkbox";
    element.checked = checked;
    await click(element);
  };
  const buttonStates = () => Array.from(document.querySelectorAll("button"), (item) => item.disabled);
  return { document, decided, button, click, type, tick, buttonStates, finish: () => act(async () => settle.resolve()) };
}

const twoRules = { rules: [{ rule: "Bash(git status)", agy_rule: "command(git)" }, { rule: "Bash(npm test)", agy_rule: null }] };

test("Allow sends the ticked rules as edited, one per line, without the deny note", async (t) => {
  const card = await mountCard(t, twoRules);
  const field = (label) => card.document.querySelector(`[aria-label="${label}"]`);
  await card.type(card.document.querySelector("#perm-note-1"), "not sent with an allow");

  await card.type(field("Rule 2"), "  Bash(npm run lint)  ");
  await card.click(card.button("Allow once"));
  assert.deepEqual(card.decided[0], [1, "once", "Bash(git status)\nBash(npm run lint)", undefined]);
  assert.deepEqual(card.buttonStates(), [true, true, true], "no second decision while one is pending");
  await card.finish();
  assert.deepEqual(card.buttonStates(), [false, false, false]);

  await card.tick(card.document.querySelector('input[type="checkbox"]'), false);
  assert.equal(field("Rule 1").disabled, true);
  await card.click(card.button("Always allow in this project"));
  assert.deepEqual(card.decided[1], [1, "always", "Bash(npm run lint)", undefined]);
  await card.finish();

  await card.type(field("Rule 2"), "  ");
  assert.equal(card.button("Allow once").disabled, true, "nothing is left to grant");
  assert.equal(card.button("Always allow in this project").disabled, true);
  assert.equal(card.button("Deny").disabled, false);
});

test("Deny sends the trimmed reason and never a rule", async (t) => {
  const card = await mountCard(t, {});

  await card.type(card.document.querySelector("#perm-note-1"), "  use npm ci  ");
  await card.click(card.button("Deny"));
  assert.deepEqual(card.decided[0], [1, "deny", undefined, "use npm ci"]);
  await card.finish();

  await card.type(card.document.querySelector("#perm-note-1"), "   ");
  await card.click(card.button("Deny"));
  assert.deepEqual(card.decided[1], [1, "deny", undefined, undefined]);
  await card.finish();
});

test("a run that cannot be saved as a rule is allowed once with an empty rule", async (t) => {
  const card = await mountCard(t, { rule: "", rules: [], in_turn: true });

  await card.click(card.button("Allow once"));

  assert.deepEqual(card.decided[0], [1, "once", "", undefined]);
  await card.finish();
});

test("the card names its requester, and a risky one is marked", () => {
  const plain = card({ reason: "Run the tests." });
  assert.match(plain, /^<div class="strip" data-permission-id="1" tabindex="-1" role="group" aria-label="Permission request from Claude">/);
  assert.match(plain, /<div><b>Claude<\/b> needs permission to run:<\/div><pre class="perm-cmd mono">npm test<\/pre><p class="perm-reason">Run the tests\.<\/p>/);
  assert.doesNotMatch(plain, /Risky command/);

  const risky = card({ dangerous: true });
  assert.match(risky, /style="border:1px solid var\(--err\)"/);
  assert.match(risky, /<div class="err small"><b>Risky command<\/b><\/div>/);
  assert.deepEqual(buttons(risky), ["Allow once", "Deny"], "a risky command is never always allowed");
});

test("Antigravity preselects only the rules it can save, unless there is just one", () => {
  const ticked = (html) => Array.from(html.matchAll(/<input type="checkbox"[^>]*>/g), ([tag]) => tag.includes("checked"));
  assert.deepEqual(ticked(card({ provider: "antigravity", ...twoRules })), [true, false]);
  assert.deepEqual(ticked(card(twoRules)), [true, true]);
  const single = card({ provider: "antigravity", rule: "Read(x)" });
  assert.match(single, /value="Read\(x\)"/);
  assert.doesNotMatch(single, /disabled=""[^>]*value="Read\(x\)"/);
  assert.match(single, /Not supported by Antigravity/);
});
