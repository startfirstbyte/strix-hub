import assert from "node:assert/strict";
import { after, before, test } from "node:test";
import { notifyManager, QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { parseHTML } from "linkedom";
import { act, createElement } from "react";
import { createServer } from "vite";

const { window, document } = parseHTML("<html><body><div id='root'></div></body></html>");
document.oninput = null;
const globals = {
  window,
  document,
  IS_REACT_ACT_ENVIRONMENT: true,
};
const previous = new Map();
let server, Skills, hub, createRoot;

before(async () => {
  for (const [name, value] of Object.entries(globals)) {
    previous.set(name, Object.getOwnPropertyDescriptor(globalThis, name));
    Object.defineProperty(globalThis, name, { configurable: true, writable: true, value });
  }
  server = await createServer({
    configFile: false,
    optimizeDeps: { noDiscovery: true },
    server: { middlewareMode: true, watch: null, ws: false },
  });
  ({ default: Skills } = await server.ssrLoadModule("/src/components/workspace/Skills.tsx"));
  ({ hub } = await server.ssrLoadModule("/src/lib/api.ts"));
  ({ createRoot } = await import("react-dom/client"));
  notifyManager.setScheduler(queueMicrotask);
});

after(async () => {
  notifyManager.setScheduler((callback) => setTimeout(callback, 0));
  await server?.close();
  for (const [name, descriptor] of previous) {
    if (descriptor) Object.defineProperty(globalThis, name, descriptor);
    else delete globalThis[name];
  }
});

const text = () => document.getElementById("root").textContent;
const button = (label) =>
  Array.from(document.querySelectorAll("button")).find((item) => item.textContent.trim() === label);
const click = (element) => act(async () => element.dispatchEvent(new window.Event("click", { bubbles: true })));

function setValue(element, value) {
  // linkedom leaves input.type unset, and React only fires onChange for known text types.
  if (element.tagName === "INPUT" && !element.type) {
    element.type = element.getAttribute("type") || "text";
  }
  Object.getOwnPropertyDescriptor(Object.getPrototypeOf(element), "value").set.call(element, value);
  return act(async () => element.dispatchEvent(new window.Event("input", { bubbles: true })));
}

function newClient(t) {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  t.after(() => client.clear());
  return client;
}

async function mountSkills(t, client) {
  const root = createRoot(document.getElementById("root"));
  let mounted = true;
  const unmount = async () => {
    if (mounted) await act(async () => root.unmount());
    mounted = false;
  };
  t.after(unmount);
  await act(async () => root.render(createElement(QueryClientProvider, { client }, createElement(Skills))));
  return unmount;
}

const activeSkill = {
  id: 1,
  name: "Reply style",
  revision: 3,
  revision_id: 30,
  archived: false,
  updated_at: 1734700000,
  created_at: 1734600000,
  instructions: "Be concise.",
};

const secondActiveSkill = {
  id: 3,
  name: "Code review",
  revision: 1,
  revision_id: 31,
  archived: false,
  updated_at: 1734650000,
  created_at: 1734650000,
  instructions: "Cite file and line.",
};

const archivedSkill = {
  id: 2,
  name: "Legacy standup",
  revision: 2,
  revision_id: 20,
  archived: true,
  updated_at: 1734500000,
  created_at: 1734400000,
  instructions: "## Standup\n- Yesterday\n- Today",
};

test("renders empty state when there are no active skills", async (t) => {
  const client = newClient(t);
  t.mock.method(hub, "skills", async () => []);

  await mountSkills(t, client);

  assert.match(text(), /No skills yet/);
  assert.match(text(), /Reusable Markdown instructions you can pick when sending a room message/);
  assert.ok(button("New skill"));
});

test("create with blank fields shows both inline field errors from an invalid outcome", async (t) => {
  const client = newClient(t);
  t.mock.method(hub, "skills", async () => []);
  const created = t.mock.method(hub, "createSkill", async () => ({
    status: "invalid",
    fields: { name: "Enter a name", instructions: "Enter instructions" },
  }));

  await mountSkills(t, client);
  await click(button("New skill"));
  await click(button("Save"));

  assert.equal(created.mock.callCount(), 1);
  assert.deepEqual(created.mock.calls[0].arguments[0], { name: "", instructions: "" });
  assert.match(text(), /Enter a name/);
  assert.match(text(), /Enter instructions/);
  assert.equal(document.getElementById("skill-name").getAttribute("aria-invalid"), "true");
  assert.equal(document.getElementById("skill-instructions").getAttribute("aria-invalid"), "true");
  assert.doesNotMatch(text(), /Saved - revision/);
});

test("stale save conflict shows notice, keeps draft, disables Save, and Load latest replaces draft", async (t) => {
  const client = newClient(t);
  const serverLatest = {
    ...activeSkill,
    revision: 4,
    revision_id: 40,
    instructions: "Server revision 4 instructions.",
  };
  t.mock.method(hub, "skills", async () => [activeSkill]);
  t.mock.method(hub, "skill", async () => activeSkill);
  const edited = t.mock.method(hub, "editSkill", async () => ({
    status: "conflict",
    skill: serverLatest,
  }));

  await mountSkills(t, client);
  assert.equal(button("Save").disabled, true, "Save is disabled when there are no changes");
  assert.equal(button("Discard changes").disabled, true, "Discard is disabled when clean");

  const instructionsBox = document.getElementById("skill-instructions");
  await setValue(instructionsBox, "My unsaved draft text.");
  assert.equal(button("Save").disabled, false);

  await click(button("Save"));

  assert.equal(edited.mock.callCount(), 1);
  assert.deepEqual(edited.mock.calls[0].arguments, [
    1,
    { name: "Reply style", instructions: "My unsaved draft text." },
    30,
  ]);
  assert.match(text(), /This skill changed since you opened it\. It is now revision 4\. Your draft is kept\./);
  assert.match(text(), /Copy your draft if you need it, then load the latest revision to continue\./);
  assert.equal(document.getElementById("skill-instructions").value, "My unsaved draft text.");
  assert.equal(button("Save").disabled, true, "Save stays disabled during conflict");
  assert.equal(button("Discard changes").disabled, false, "Discard stays enabled during conflict");

  await click(button("Load latest"));

  assert.doesNotMatch(text(), /This skill changed since you opened it/);
  assert.equal(document.getElementById("skill-instructions").value, "Server revision 4 instructions.");
  assert.match(text(), /Revision 4/);
  assert.equal(button("Save").disabled, true);
});

const isReadOnly = (el) => el.hasAttribute("readOnly") || el.hasAttribute("readonly") || Boolean(el.readOnly);

test("archived skill opens read-only with Restore and restores back to active", async (t) => {
  const client = newClient(t);
  let isArchived = true;
  t.mock.method(hub, "skills", async (archived) => {
    if (archived) return isArchived ? [archivedSkill] : [];
    return isArchived ? [] : [{ ...archivedSkill, archived: false }];
  });
  t.mock.method(hub, "skill", async () => ({ ...archivedSkill, archived: isArchived }));
  const restored = t.mock.method(hub, "restoreSkill", async () => {
    isArchived = false;
    return { ...archivedSkill, archived: false };
  });

  await mountSkills(t, client);
  await click(button("Archived"));

  assert.match(text(), /Archived skills are hidden from the composer\. Revision history is kept\./);
  assert.equal(isReadOnly(document.getElementById("skill-name")), true);
  assert.equal(isReadOnly(document.getElementById("skill-instructions")), true);
  assert.ok(button("Restore"));
  assert.equal(button("Save"), undefined);

  await click(button("Restore"));

  assert.equal(restored.mock.callCount(), 1);
  assert.deepEqual(restored.mock.calls[0].arguments, [2]);
  assert.equal(isReadOnly(document.getElementById("skill-name")), false);
  assert.ok(button("Save"));
  assert.match(text(), /Skill restored/);
});

test("saving a valid edit shows Saved toast and disables Save again", async (t) => {
  const client = newClient(t);
  const updated = { ...activeSkill, revision: 4, revision_id: 40, instructions: "Updated body." };
  t.mock.method(hub, "skills", async () => [activeSkill]);
  t.mock.method(hub, "skill", async () => activeSkill);
  t.mock.method(hub, "editSkill", async () => ({ status: "saved", skill: updated }));

  await mountSkills(t, client);
  await setValue(document.getElementById("skill-instructions"), "Updated body.");
  await click(button("Save"));

  assert.match(text(), /Saved - revision 4/);
  assert.match(text(), /Revision 4/);
  assert.equal(button("Save").disabled, true);
});

test("failed list read renders error with Retry instead of empty state", async (t) => {
  const client = newClient(t);
  let reads = 0;
  t.mock.method(hub, "skills", async () => {
    if (++reads === 1) throw new Error("Hub offline");
    return [activeSkill];
  });
  t.mock.method(hub, "skill", async () => activeSkill);

  await mountSkills(t, client);

  assert.match(text(), /Could not load skills:.*Hub offline/);
  assert.doesNotMatch(text(), /No skills yet/);

  await click(button("Retry"));

  assert.doesNotMatch(text(), /Hub offline/);
  assert.match(text(), /Reply style/);
});

test("keeps the selected skill and unsaved draft in the editor when search hides it", async (t) => {
  const client = newClient(t);
  const byId = new Map([
    [activeSkill.id, activeSkill],
    [secondActiveSkill.id, secondActiveSkill],
  ]);
  t.mock.method(hub, "skills", async () => [activeSkill, secondActiveSkill]);
  t.mock.method(hub, "skill", async (id) => byId.get(id));

  await mountSkills(t, client);

  const skillButton = Array.from(document.querySelectorAll(".list-item-btn")).find((item) =>
    item.textContent.includes("Reply style"),
  );
  await click(skillButton);

  const nameInput = document.getElementById("skill-name");
  await setValue(nameInput, "Reply style draft");

  const searchInput = document.querySelector("input[type='search']");
  await setValue(searchInput, "Code review");

  const visibleTitles = () =>
    Array.from(document.querySelectorAll(".list-item-title"), (el) => el.textContent.trim());
  assert.deepEqual(visibleTitles(), ["Code review"]);
  assert.equal(document.getElementById("skill-name").value, "Reply style draft");

  await setValue(searchInput, "no-skill-matches-this");

  assert.deepEqual(visibleTitles(), []);
  assert.equal(document.getElementById("skill-name").value, "Reply style draft");
  assert.match(text(), /No matching skills\./);
});
