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
  // Every saved skill reads its trusts; tests about them override this.
  hub.skillScriptTrusts = async () => [];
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
  description: "Use when replying with a status update.",
  enabled: true,
  revision: 3,
  revision_id: 30,
  archived: false,
  updated_at: 1734700000,
  created_at: 1734600000,
  instructions: "Be concise.",
  proposed_by: null,
  document_count: 0,
  documents: [],
  script_count: 0,
  scripts: [],
};

const secondActiveSkill = {
  id: 3,
  name: "Code review",
  description: "Use when reviewing a diff.",
  enabled: false,
  revision: 1,
  revision_id: 31,
  archived: false,
  updated_at: 1734650000,
  created_at: 1734650000,
  instructions: "Cite file and line.",
  proposed_by: null,
  document_count: 0,
  documents: [],
  script_count: 0,
  scripts: [],
};

const archivedSkill = {
  id: 2,
  name: "Legacy standup",
  description: "Use for the daily standup.",
  enabled: false,
  revision: 2,
  revision_id: 20,
  archived: true,
  updated_at: 1734500000,
  created_at: 1734400000,
  instructions: "## Standup\n- Yesterday\n- Today",
  proposed_by: null,
  document_count: 0,
  documents: [],
  script_count: 0,
  scripts: [],
};

test("renders empty state when there are no active skills", async (t) => {
  const client = newClient(t);
  t.mock.method(hub, "skills", async () => []);

  await mountSkills(t, client);

  assert.match(text(), /No skills yet/);
  assert.match(text(), /Reusable Markdown instructions\. Turn a skill on and agents use it when it fits/);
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
  assert.deepEqual(created.mock.calls[0].arguments[0], {
    name: "",
    description: "",
    instructions: "",
    documents: [],
    scripts: [],
  });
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
    {
      name: "Reply style",
      description: "Use when replying with a status update.",
      instructions: "My unsaved draft text.",
      documents: [],
      scripts: [],
    },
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

test("Discard during a save conflict starts over from the latest revision", async (t) => {
  const client = newClient(t);
  const serverLatest = { ...activeSkill, revision: 4, revision_id: 40, instructions: "Server revision 4 instructions." };
  t.mock.method(hub, "skills", async () => [activeSkill]);
  t.mock.method(hub, "skill", async () => activeSkill);
  t.mock.method(hub, "editSkill", async () => ({ status: "conflict", skill: serverLatest }));
  await mountSkills(t, client);
  await setValue(document.getElementById("skill-instructions"), "My unsaved draft text.");
  await click(button("Save"));

  await click(button("Discard changes"));

  assert.doesNotMatch(text(), /This skill changed since you opened it/);
  assert.equal(document.getElementById("skill-instructions").value, "Server revision 4 instructions.");
  assert.match(text(), /Revision 4/);
  assert.equal(button("Save").disabled, true);
  assert.equal(button("Discard changes").disabled, true);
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

  assert.match(text(), /Archived skills are not offered to agents\. Revision history, reference documents, scripts, and the on\/off switch are kept\./);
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

const listSwitch = (name) =>
  Array.from(document.querySelectorAll(".split-items button[role='switch']")).find((item) =>
    item.getAttribute("aria-label").endsWith(` ${name}`),
  );
const editorSwitch = () => document.querySelector(".editor-head button[role='switch']");
const descriptionBox = () => document.getElementById("skill-description");

test("the list shows the note, a switch for each active skill, and Off in the meta of an off skill", async (t) => {
  const client = newClient(t);
  t.mock.method(hub, "skills", async () => [activeSkill, secondActiveSkill]);
  t.mock.method(hub, "skill", async () => activeSkill);

  await mountSkills(t, client);

  assert.match(text(), /Agents choose from skills that are on\./);
  const on = listSwitch("Reply style");
  assert.equal(on.getAttribute("aria-label"), "Turn off Reply style");
  assert.equal(on.getAttribute("aria-checked"), "true");
  assert.equal(on.disabled, false);
  const off = listSwitch("Code review");
  assert.equal(off.getAttribute("aria-label"), "Turn on Code review");
  assert.equal(off.getAttribute("aria-checked"), "false");
  const rows = Array.from(document.querySelectorAll(".split-items li"), (row) => row.textContent);
  assert.doesNotMatch(rows[0], /Off/);
  assert.match(rows[1], /Off · Revision 1 · edited/);
  assert.equal(document.querySelector(".split-items .list-item-btn button"), null, "no nested buttons");
});

test("a proposed skill shows who proposed it in the list and the editor", async (t) => {
  const client = newClient(t);
  const proposed = { ...secondActiveSkill, proposed_by: "Claude" };
  t.mock.method(hub, "skills", async () => [activeSkill, proposed]);
  t.mock.method(hub, "skill", async () => proposed);

  await mountSkills(t, client);

  const rows = Array.from(document.querySelectorAll(".split-items li"), (row) => row.textContent);
  assert.doesNotMatch(rows[0], /Proposed by/);
  assert.match(rows[1], /Off · Proposed by Claude · Revision 1/);
  await act(async () => {
    Array.from(document.querySelectorAll(".split-items .list-item-btn"))
      .find((b) => b.textContent.includes("Code review"))
      .click();
  });
  const chips = Array.from(document.querySelectorAll(".editor-head .chip"), (c) => c.textContent);
  assert.ok(chips.includes("Proposed by Claude"), chips.join("|"));
});

test("a skill without a description has a disabled switch that explains itself in the list and the editor", async (t) => {
  const client = newClient(t);
  const bare = { ...secondActiveSkill, description: "" };
  t.mock.method(hub, "skills", async () => [bare, activeSkill]);
  t.mock.method(hub, "skill", async () => bare);
  const toggled = t.mock.method(hub, "setSkillEnabled", async () => bare);

  await mountSkills(t, client);

  const rowSwitch = listSwitch("Code review");
  assert.equal(rowSwitch.disabled, true);
  const hint = document.getElementById(rowSwitch.getAttribute("aria-describedby"));
  assert.equal(hint.textContent, "Add when to use this skill before turning it on.");
  assert.equal(listSwitch("Reply style").getAttribute("aria-describedby"), null);
  assert.equal(editorSwitch().disabled, true);
  assert.equal(
    document.getElementById(editorSwitch().getAttribute("aria-describedby")).textContent,
    "Add when to use this skill before turning it on.",
  );
  assert.match(document.querySelector(".editor-head").textContent, /Off/);

  await click(rowSwitch);
  assert.equal(toggled.mock.callCount(), 0);
});

test("turning a skill on from the list saves at once, updates the editor and shows a toast", async (t) => {
  const client = newClient(t);
  let current = { ...secondActiveSkill };
  t.mock.method(hub, "skills", async () => [current]);
  t.mock.method(hub, "skill", async () => current);
  const toggled = t.mock.method(hub, "setSkillEnabled", async (_id, enabled) => {
    current = { ...current, enabled };
    return current;
  });

  await mountSkills(t, client);
  assert.match(document.querySelector(".editor-head").textContent, /Off/);

  await click(listSwitch("Code review"));

  assert.deepEqual(toggled.mock.calls[0].arguments, [3, true]);
  assert.match(text(), /Code review is on\. Agents can choose it from their next turn\./);
  assert.equal(listSwitch("Code review").getAttribute("aria-checked"), "true");
  assert.equal(editorSwitch().getAttribute("aria-checked"), "true");
  assert.match(document.querySelector(".editor-head").textContent, /On/);
  assert.doesNotMatch(document.querySelector(".split-items").textContent, /Off/);

  await click(editorSwitch());

  assert.deepEqual(toggled.mock.calls[1].arguments, [3, false]);
  assert.match(text(), /Code review is off\. Agents will not use it from their next turn\./);
  assert.equal(listSwitch("Code review").getAttribute("aria-checked"), "false");
});

test("turning a skill off keeps the unsaved draft and the selection", async (t) => {
  const client = newClient(t);
  const byId = new Map([
    [activeSkill.id, { ...activeSkill }],
    [secondActiveSkill.id, { ...secondActiveSkill }],
  ]);
  t.mock.method(hub, "skills", async () => [...byId.values()]);
  t.mock.method(hub, "skill", async (id) => byId.get(id));
  t.mock.method(hub, "setSkillEnabled", async (id, enabled) => {
    byId.set(id, { ...byId.get(id), enabled });
    return byId.get(id);
  });

  await mountSkills(t, client);
  await setValue(document.getElementById("skill-name"), "Reply style draft");
  await setValue(descriptionBox(), "My unsaved description.");

  await click(listSwitch("Reply style"));

  assert.equal(listSwitch("Reply style").getAttribute("aria-checked"), "false");
  assert.equal(document.getElementById("skill-name").value, "Reply style draft");
  assert.equal(descriptionBox().value, "My unsaved description.");
  assert.equal(button("Save").disabled, false, "the draft is still dirty");
  assert.equal(document.querySelector(".list-item-btn[aria-current='true']").textContent.includes("Reply style"), true);
  assert.equal(editorSwitch().getAttribute("aria-checked"), "false");
});

test("a draft description does not turn the switch on before it is saved", async (t) => {
  const client = newClient(t);
  const bare = { ...secondActiveSkill, description: "" };
  t.mock.method(hub, "skills", async () => [bare]);
  t.mock.method(hub, "skill", async () => bare);

  await mountSkills(t, client);
  await setValue(descriptionBox(), "Use when reviewing a diff.");

  assert.equal(editorSwitch().disabled, true);
});

test("a failed switch request shows the error and keeps the old state", async (t) => {
  const client = newClient(t);
  t.mock.method(hub, "skills", async () => [activeSkill]);
  t.mock.method(hub, "skill", async () => activeSkill);
  t.mock.method(hub, "setSkillEnabled", async () => {
    throw new Error("Restore the skill to turn it on or off");
  });

  await mountSkills(t, client);
  await click(listSwitch("Reply style"));

  const alert = document.querySelector(".split-list [role='alert']");
  assert.match(alert.textContent, /Restore the skill to turn it on or off/);
  assert.equal(listSwitch("Reply style").getAttribute("aria-checked"), "true");
  assert.equal(listSwitch("Reply style").disabled, false, "the switch works again after the error");
  assert.doesNotMatch(text(), /is off\./);

  await click(button("Dismiss"));
  assert.equal(document.querySelector(".split-list [role='alert']"), null);
});

test("a second click on a switch is ignored while its request runs", async (t) => {
  const client = newClient(t);
  t.mock.method(hub, "skills", async () => [activeSkill]);
  t.mock.method(hub, "skill", async () => activeSkill);
  const pending = Promise.withResolvers();
  const toggled = t.mock.method(hub, "setSkillEnabled", () => pending.promise);

  await mountSkills(t, client);
  await click(listSwitch("Reply style"));
  await click(listSwitch("Reply style"));

  assert.equal(toggled.mock.callCount(), 1);
  assert.equal(listSwitch("Reply style").disabled, true);
  assert.equal(editorSwitch().disabled, true);

  await act(async () => pending.resolve({ ...activeSkill, enabled: false }));
  assert.equal(listSwitch("Reply style").disabled, false);
});

test("the When to use counter turns red over 300 characters and counts trimmed characters", async (t) => {
  const client = newClient(t);
  t.mock.method(hub, "skills", async () => [activeSkill]);
  t.mock.method(hub, "skill", async () => activeSkill);

  await mountSkills(t, client);
  const counter = () => descriptionBox().parentElement.querySelector(".field-count");

  await setValue(descriptionBox(), "  ab  ");
  assert.equal(counter().textContent, "2/300");
  assert.equal(counter().className.includes("is-err"), false);
  assert.match(text(), /Agents read this to decide when the skill fits\./);
  assert.equal(descriptionBox().getAttribute("placeholder"), "Describe when agents should pick this skill…");

  await setValue(descriptionBox(), "x".repeat(301));
  assert.equal(counter().textContent, "301/300");
  assert.equal(counter().className.includes("is-err"), true);
  assert.equal(descriptionBox().getAttribute("aria-invalid"), "true");

  await setValue(descriptionBox(), "x".repeat(300));
  assert.equal(counter().className.includes("is-err"), false);
});

test("saving sends the description and shows a Hub field error under the field", async (t) => {
  const client = newClient(t);
  t.mock.method(hub, "skills", async () => [activeSkill]);
  t.mock.method(hub, "skill", async () => activeSkill);
  const edited = t.mock.method(hub, "editSkill", async () => ({
    status: "invalid",
    fields: { description: "Describe when to use this skill, or turn it off first" },
  }));

  await mountSkills(t, client);
  // linkedom does not report a textarea cleared to "" as a change, so use blank text.
  await setValue(descriptionBox(), "   ");
  await click(button("Save"));

  assert.deepEqual(edited.mock.calls[0].arguments, [
    1,
    { name: "Reply style", description: "   ", instructions: "Be concise.", documents: [], scripts: [] },
    30,
  ]);
  assert.match(text(), /Describe when to use this skill, or turn it off first/);
  assert.equal(descriptionBox().getAttribute("aria-invalid"), "true");

  await setValue(descriptionBox(), "Use for status.");
  assert.doesNotMatch(text(), /or turn it off first/);
});

test("saving a new description enables the switch and keeps the skill's on state", async (t) => {
  const client = newClient(t);
  const bare = { ...secondActiveSkill, description: "" };
  const saved = { ...bare, description: "Use when reviewing a diff.", revision: 2, revision_id: 41 };
  t.mock.method(hub, "skills", async () => [bare]);
  t.mock.method(hub, "skill", async () => bare);
  t.mock.method(hub, "editSkill", async () => ({ status: "saved", skill: saved }));

  await mountSkills(t, client);
  assert.equal(editorSwitch().disabled, true);
  await setValue(descriptionBox(), "Use when reviewing a diff.");
  await click(button("Save"));

  assert.equal(editorSwitch().disabled, false);
  assert.equal(document.querySelector(".editor-switch-hint"), null);
});

test("an archived skill has no switch and a read-only description", async (t) => {
  const client = newClient(t);
  t.mock.method(hub, "skills", async (archived) => (archived ? [archivedSkill] : []));
  t.mock.method(hub, "skill", async () => archivedSkill);

  await mountSkills(t, client);
  await click(button("Archived"));

  assert.equal(document.querySelector("button[role='switch']"), null);
  assert.equal(isReadOnly(descriptionBox()), true);
  assert.match(text(), /Restore this skill to edit it or turn it on again\./);
  assert.doesNotMatch(document.querySelector(".split-items").textContent, /Off/);
});

const utf8Bytes = (value) => new TextEncoder().encode(value);
const fakeFile = (name, bytesOrText) => {
  const bytes = typeof bytesOrText === "string" ? utf8Bytes(bytesOrText) : bytesOrText;
  return {
    name,
    size: bytes.byteLength,
    arrayBuffer: async () => bytes.buffer.slice(bytes.byteOffset, bytes.byteOffset + bytes.byteLength),
  };
};

async function pickFiles(input, files) {
  Object.defineProperty(input, "files", { configurable: true, value: files });
  await act(async () => input.dispatchEvent(new window.Event("change", { bubbles: true })));
  // Wait for async File.arrayBuffer() reads and state flush.
  await act(async () => Promise.resolve());
}

const sampleDocs = [
  { id: 101, name: "release-template.md", media_type: "text/markdown", size_bytes: 1200, sha256: "aaa" },
  { id: 102, name: "labels.json", media_type: "application/json", size_bytes: 400, sha256: "bbb" },
];

test("documents can be added, replaced, removed, undone, previewed, and saved as the full set", async (t) => {
  const client = newClient(t);
  const withDocs = { ...activeSkill, document_count: 2, documents: sampleDocs };
  const afterSave = {
    ...withDocs,
    revision: 4,
    revision_id: 40,
    document_count: 2,
    documents: [
      sampleDocs[0],
      { id: 103, name: "checklist.md", media_type: "text/markdown", size_bytes: 18, sha256: "ccc" },
    ],
  };
  t.mock.method(hub, "skills", async () => [withDocs]);
  t.mock.method(hub, "skill", async () => withDocs);
  const loadedDoc = t.mock.method(hub, "skillDocument", async (_id, _rev, docId) => ({
    ...sampleDocs.find((d) => d.id === docId),
    content: docId === 101 ? "# Release template" : "{\"bug\":\"Bug\"}",
  }));
  const edited = t.mock.method(hub, "editSkill", async () => ({ status: "saved", skill: afterSave }));

  await mountSkills(t, client);

  assert.match(document.querySelector(".split-items").textContent, /Revision 3 · 2 documents · edited/);
  assert.match(text(), /2 of 10 · 2 KB of 256 KB/);

  // Preview a saved document.
  await click(document.querySelector('button[aria-label="Preview release-template.md"]'));
  assert.equal(loadedDoc.mock.callCount(), 1);
  assert.match(document.querySelector(".doc-preview-code").textContent, /# Release template/);
  await click(button("Close"));
  assert.equal(document.querySelector(".doc-preview"), null);

  // Remove labels.json, then Undo, then Remove again.
  await click(document.querySelector('button[aria-label="Remove labels.json"]'));
  assert.match(text(), /Removed/);
  assert.equal(button("Save").disabled, false);
  await click(document.querySelector('button[aria-label="Undo removing labels.json"]'));
  assert.equal(button("Save").disabled, true);
  await click(document.querySelector('button[aria-label="Remove labels.json"]'));

  // Add a new document and replace release-template.md.
  const addInput = document.querySelector('input[aria-label="Add reference document file"]');
  await pickFiles(addInput, [fakeFile("checklist.md", "- Check migrations")]);
  assert.match(text(), /checklist\.md/);
  assert.match(text(), /New/);

  // Preview the draft document without calling Hub.
  await click(document.querySelector('button[aria-label="Preview checklist.md"]'));
  assert.equal(loadedDoc.mock.callCount(), 1);
  assert.equal(document.querySelector(".doc-preview-code").textContent, "- Check migrations");
  await click(button("Close"));

  // Replace release-template.md with new content.
  await click(document.querySelector('button[aria-label="Replace release-template.md"]'));
  const replaceInput = document.querySelector('input[aria-label="Replace reference document file"]');
  await pickFiles(replaceInput, [fakeFile("release-template.md", "# Updated template")]);
  assert.match(text(), /Replaced/);

  // Save sends the full active document set.
  await click(button("Save"));
  assert.equal(edited.mock.callCount(), 1);
  assert.deepEqual(edited.mock.calls[0].arguments[1].documents, [
    { name: "release-template.md", content: "# Updated template" },
    { name: "checklist.md", content: "- Check migrations" },
  ]);
  assert.match(text(), /Saved - revision 4/);
});

test("saving a skill with unchanged saved documents fetches their content before sending the full set", async (t) => {
  const client = newClient(t);
  const withDocs = { ...activeSkill, document_count: 1, documents: [sampleDocs[0]] };
  t.mock.method(hub, "skills", async () => [withDocs]);
  t.mock.method(hub, "skill", async () => withDocs);
  const fetched = t.mock.method(hub, "skillDocument", async () => ({
    ...sampleDocs[0],
    content: "# Stored template",
  }));
  const edited = t.mock.method(hub, "editSkill", async () => ({
    status: "saved",
    skill: { ...withDocs, revision: 4, revision_id: 40, instructions: "Updated body." },
  }));

  await mountSkills(t, client);
  await setValue(document.getElementById("skill-instructions"), "Updated body.");
  await click(button("Save"));

  assert.equal(fetched.mock.callCount(), 1);
  assert.deepEqual(fetched.mock.calls[0].arguments, [1, 3, 101]);
  assert.deepEqual(edited.mock.calls[0].arguments[1].documents, [
    { name: "release-template.md", content: "# Stored template" },
  ]);
});

test("document validation rejects oversize, unsupported type, case-insensitive duplicates, and invalid UTF-8", async (t) => {
  const client = newClient(t);
  const withDocs = { ...activeSkill, document_count: 1, documents: [sampleDocs[0]] };
  t.mock.method(hub, "skills", async () => [withDocs]);
  t.mock.method(hub, "skill", async () => withDocs);

  await mountSkills(t, client);
  const addInput = document.querySelector('input[aria-label="Add reference document file"]');
  let unexpectedReads = 0;
  const oversize = {
    name: "style-guide.md",
    size: 65 * 1024,
    arrayBuffer: async () => {
      unexpectedReads += 1;
      return utf8Bytes("a".repeat(65 * 1024)).buffer;
    },
  };
  const binaryPng = {
    name: "diagram.png",
    size: 5,
    arrayBuffer: async () => {
      unexpectedReads += 1;
      return new Uint8Array([0x89, 0x50, 0x4e, 0x47, 0xff]).buffer;
    },
  };

  await pickFiles(addInput, [
    oversize,
    binaryPng,
    fakeFile("Release-Template.md", "duplicate"),
    fakeFile("contacts.csv", new Uint8Array([0xff, 0xfe, 0x00])),
  ]);

  const errors = document.querySelector(".doc-errors")?.textContent ?? "";
  assert.equal(unexpectedReads, 0, "oversize and unsupported files are rejected before reading their bytes");
  assert.match(errors, /Each document must be 64 KB or smaller/);
  assert.match(errors, /diagram\.png is not supported/);
  assert.doesNotMatch(errors, /diagram\.png is not valid UTF-8/);
  assert.match(errors, /Release-Template\.md is already attached/);
  assert.match(errors, /contacts\.csv is not valid UTF-8 text/);
  assert.equal(button("Save").disabled, true, "rejected files do not dirty the draft");
});

test("discarding a draft ignores a file read that finishes afterward", async (t) => {
  const client = newClient(t);
  const withDocs = { ...activeSkill, document_count: 1, documents: [sampleDocs[0]] };
  t.mock.method(hub, "skills", async () => [withDocs]);
  t.mock.method(hub, "skill", async () => withDocs);

  await mountSkills(t, client);
  await setValue(document.getElementById("skill-instructions"), "Edited body.");
  const pendingRead = Promise.withResolvers();
  const slowFile = {
    name: "late-notes.md",
    size: 12,
    arrayBuffer: () => pendingRead.promise,
  };
  const addInput = document.querySelector('input[aria-label="Add reference document file"]');
  Object.defineProperty(addInput, "files", { configurable: true, value: [slowFile] });
  await act(async () => addInput.dispatchEvent(new window.Event("change", { bubbles: true })));

  // Discard resets the draft epoch before the file finishes reading.
  await click(button("Discard changes"));
  assert.equal(button("Save").disabled, true);

  await act(async () => {
    const bytes = utf8Bytes("Late content");
    pendingRead.resolve(bytes.buffer.slice(bytes.byteOffset, bytes.byteOffset + bytes.byteLength));
    await Promise.resolve();
  });

  assert.doesNotMatch(text(), /late-notes\.md/);
  assert.equal(button("Save").disabled, true);
});

/** A picked file whose bytes arrive only when the test calls `finish` or `fail`. */
function slowFile(name, content) {
  const read = Promise.withResolvers();
  const bytes = utf8Bytes(content);
  return {
    file: { name, size: bytes.byteLength, arrayBuffer: () => read.promise },
    finish: () =>
      act(async () => {
        read.resolve(bytes.buffer.slice(bytes.byteOffset, bytes.byteOffset + bytes.byteLength));
        await Promise.resolve();
      }),
    fail: (error) =>
      act(async () => {
        read.reject(error);
        await Promise.resolve();
      }),
  };
}

async function startPick(input, files) {
  Object.defineProperty(input, "files", { configurable: true, value: files });
  await act(async () => input.dispatchEvent(new window.Event("change", { bubbles: true })));
}

test("Save waits for a picked file that is still being read and then saves it", async (t) => {
  const client = newClient(t);
  t.mock.method(hub, "skills", async () => [activeSkill]);
  t.mock.method(hub, "skill", async () => activeSkill);
  const edited = t.mock.method(hub, "editSkill", async () => ({
    status: "saved",
    skill: { ...activeSkill, revision: 4, revision_id: 40, instructions: "Edited body." },
  }));

  await mountSkills(t, client);
  await setValue(document.getElementById("skill-instructions"), "Edited body.");
  const pending = slowFile("late-notes.md", "Late content");
  await startPick(document.querySelector('input[aria-label="Add reference document file"]'), [pending.file]);

  assert.equal(button("Save").disabled, true, "Save waits while the file is read");
  assert.match(text(), /Reading files…/);
  await click(button("Save"));
  assert.equal(edited.mock.callCount(), 0);

  await pending.finish();
  assert.doesNotMatch(text(), /Reading files…/);
  assert.match(text(), /late-notes\.md/);
  assert.equal(button("Save").disabled, false);
  await click(button("Save"));
  assert.deepEqual(edited.mock.calls[0].arguments[1].documents, [
    { name: "late-notes.md", content: "Late content" },
  ]);
});

test("Remove drops a Replace whose file finishes reading afterward", async (t) => {
  const client = newClient(t);
  const withDocs = { ...activeSkill, document_count: 1, documents: [sampleDocs[0]] };
  t.mock.method(hub, "skills", async () => [withDocs]);
  t.mock.method(hub, "skill", async () => withDocs);
  const edited = t.mock.method(hub, "editSkill", async () => ({
    status: "saved",
    skill: { ...withDocs, revision: 4, revision_id: 40, document_count: 0, documents: [] },
  }));

  await mountSkills(t, client);
  await click(document.querySelector('button[aria-label="Replace release-template.md"]'));
  const pending = slowFile("release-template.md", "# Late replacement");
  await startPick(document.querySelector('input[aria-label="Replace reference document file"]'), [pending.file]);
  await click(document.querySelector('button[aria-label="Remove release-template.md"]'));
  await pending.finish();

  const row = document.querySelector(".doc-row");
  assert.match(row.className, /is-removed/);
  assert.doesNotMatch(text(), /Replaced/);
  await click(button("Save"));
  assert.deepEqual(edited.mock.calls[0].arguments[1].documents, []);
});

test("a picked file that cannot be read shows an error and lets Save run again", async (t) => {
  const client = newClient(t);
  t.mock.method(hub, "skills", async () => [activeSkill]);
  t.mock.method(hub, "skill", async () => activeSkill);

  await mountSkills(t, client);
  await setValue(document.getElementById("skill-instructions"), "Edited body.");
  const pending = slowFile("locked.md", "never read");
  await startPick(document.querySelector('input[aria-label="Add reference document file"]'), [pending.file]);
  await pending.fail(new Error("The file is locked"));

  assert.match(document.querySelector(".doc-errors")?.textContent ?? "", /Could not read locked\.md: Error: The file is locked/);
  assert.doesNotMatch(text(), /Reading files…/);
  assert.equal(button("Save").disabled, false);
});

test("stale save conflict with draft document changes warns that Load latest discards them", async (t) => {
  const client = newClient(t);
  const serverLatest = {
    ...activeSkill,
    revision: 4,
    revision_id: 40,
    document_count: 1,
    documents: [sampleDocs[0]],
  };
  t.mock.method(hub, "skills", async () => [activeSkill]);
  t.mock.method(hub, "skill", async () => activeSkill);
  t.mock.method(hub, "editSkill", async () => ({ status: "conflict", skill: serverLatest }));

  await mountSkills(t, client);
  const addInput = document.querySelector('input[aria-label="Add reference document file"]');
  await pickFiles(addInput, [fakeFile("notes.md", "Draft note")]);
  await click(button("Save"));

  assert.match(text(), /Load latest will discard your unsaved text and draft document changes\./);
  await click(button("Load latest"));
  assert.match(text(), /release-template\.md/);
  assert.doesNotMatch(text(), /notes\.md/);
});

test("archived skill shows read-only documents that can still be previewed", async (t) => {
  const client = newClient(t);
  const archivedWithDocs = { ...archivedSkill, document_count: 1, documents: [sampleDocs[0]] };
  t.mock.method(hub, "skills", async (archived) => (archived ? [archivedWithDocs] : []));
  t.mock.method(hub, "skill", async () => archivedWithDocs);
  t.mock.method(hub, "skillDocument", async () => ({ ...sampleDocs[0], content: "Archived doc text" }));

  await mountSkills(t, client);
  await click(button("Archived"));

  assert.equal(document.querySelector('button[aria-label="Remove release-template.md"]'), null);
  assert.equal(document.querySelector(".doc-add-btn"), null);
  await click(document.querySelector('button[aria-label="Preview release-template.md"]'));
  assert.equal(document.querySelector(".doc-preview-code").textContent, "Archived doc text");
});

const scriptsSection = () => document.querySelector('section[aria-labelledby="scripts-heading"]');
const scriptErrors = () => scriptsSection().querySelector(".doc-errors")?.textContent ?? "";
const scriptTypes = () =>
  Array.from(scriptsSection().querySelectorAll(".doc-row .doc-type")).map((item) => item.textContent);
const addScriptInput = () => document.querySelector('input[aria-label="Add script file"]');
const replaceScriptInput = () => document.querySelector('input[aria-label="Replace script file"]');

const sampleScripts = [
  { id: 201, name: "check.sh", interpreter: "sh", size_bytes: 40, sha256: "s1" },
  { id: 202, name: "report.py", interpreter: "python", size_bytes: 2048, sha256: "s2" },
];

test("the list and editor show how many scripts a revision bundles", async (t) => {
  const client = newClient(t);
  const withScripts = { ...activeSkill, script_count: 2, scripts: sampleScripts };
  t.mock.method(hub, "skills", async () => [withScripts]);
  t.mock.method(hub, "skill", async () => withScripts);

  await mountSkills(t, client);

  assert.match(document.querySelector(".split-items").textContent, /Revision 3 · 2 scripts · edited/);
  assert.match(scriptsSection().querySelector(".doc-counter").textContent, /^2 \/ 5$/);
  assert.deepEqual(scriptTypes(), ["sh", "python"]);
  assert.match(scriptsSection().textContent, /Agents run a script only with hub_skill_run\./);
  assert.match(scriptsSection().textContent, /unless you always allow that script in the project/);
  assert.match(scriptsSection().textContent, /outside the provider's sandbox/);
  assert.equal(scriptsSection().querySelector('input[type="file"]').getAttribute("accept"), ".sh,.ps1,.py,.js,.mjs,.cjs");
});

test("each script extension picks its interpreter, a sixth script is refused, and Save sends the scripts", async (t) => {
  const client = newClient(t);
  t.mock.method(hub, "skills", async () => [activeSkill]);
  t.mock.method(hub, "skill", async () => activeSkill);
  const edited = t.mock.method(hub, "editSkill", async () => ({ status: "saved", skill: activeSkill }));

  await mountSkills(t, client);
  await pickFiles(addScriptInput(), [
    fakeFile("a.sh", "echo a"),
    fakeFile("b.PS1", "Write-Output b"),
    fakeFile("c.py", "print('c')"),
    fakeFile("d.cjs", "process.stdout.write('d')"),
    fakeFile("e.mjs", "process.stdout.write('e')"),
  ]);

  assert.deepEqual(scriptTypes(), ["sh", "pwsh", "python", "node", "node"]);
  assert.match(scriptsSection().querySelector(".doc-counter").textContent, /^5 \/ 5$/);
  assert.equal(scriptsSection().querySelector(".doc-add-btn").disabled, true);
  assert.match(scriptsSection().textContent, /A revision can have 5 scripts\. Remove one to add another\./);
  assert.equal(document.querySelector("section[aria-labelledby='docs-heading'] .doc-row"), null);

  await pickFiles(addScriptInput(), [fakeFile("f.js", "process.stdout.write('f')")]);
  assert.match(scriptErrors(), /A revision can have 5 scripts\. Remove one to add another\./);
  assert.equal(scriptTypes().length, 5);

  await click(button("Save"));
  assert.deepEqual(edited.mock.calls[0].arguments[1].scripts, [
    { name: "a.sh", content: "echo a" },
    { name: "b.PS1", content: "Write-Output b" },
    { name: "c.py", content: "print('c')" },
    { name: "d.cjs", content: "process.stdout.write('d')" },
    { name: "e.mjs", content: "process.stdout.write('e')" },
  ]);
  assert.deepEqual(edited.mock.calls[0].arguments[1].documents, []);
});

test("script validation rejects unsupported types, oversize files, duplicates, and invalid UTF-8 before Save", async (t) => {
  const client = newClient(t);
  const withScripts = { ...activeSkill, script_count: 1, scripts: [sampleScripts[0]] };
  t.mock.method(hub, "skills", async () => [withScripts]);
  t.mock.method(hub, "skill", async () => withScripts);

  await mountSkills(t, client);
  let unexpectedReads = 0;
  const unread = (name, size) => ({
    name,
    size,
    arrayBuffer: async () => {
      unexpectedReads += 1;
      return new ArrayBuffer(size);
    },
  });
  await pickFiles(addScriptInput(), [
    unread("tool.exe", 12),
    unread("notes.md", 12),
    unread("big.sh", 17 * 1024),
    fakeFile("Check.SH", "echo duplicate"),
    fakeFile("bad.py", new Uint8Array([0xff, 0xfe, 0x00])),
  ]);

  const errors = scriptErrors();
  assert.equal(unexpectedReads, 0, "unsupported and oversize files are rejected before reading their bytes");
  assert.match(errors, /tool\.exe is not supported\. Add \.sh, \.ps1, \.py, \.js, \.mjs, or \.cjs files\./);
  assert.match(errors, /notes\.md is not supported/);
  assert.match(errors, /big\.sh is 17 KB\. Each script must be 16 KB or smaller\./);
  assert.match(errors, /Check\.SH is already attached/);
  assert.match(errors, /bad\.py is not valid UTF-8 text/);
  assert.equal(button("Save").disabled, true, "rejected files do not dirty the draft");

  // A script of exactly 16 KB is accepted.
  await pickFiles(addScriptInput(), [fakeFile("full.sh", "x".repeat(16 * 1024))]);
  assert.equal(scriptErrors(), "");
  assert.equal(button("Save").disabled, false);
});

test("scripts can be previewed, replaced, removed, undone, and saved with their stored content", async (t) => {
  const client = newClient(t);
  const withScripts = { ...activeSkill, script_count: 2, scripts: sampleScripts };
  const afterSave = { ...withScripts, revision: 4, revision_id: 40, script_count: 1, scripts: [sampleScripts[0]] };
  t.mock.method(hub, "skills", async () => [withScripts]);
  t.mock.method(hub, "skill", async () => withScripts);
  const loaded = t.mock.method(hub, "skillScript", async (_id, _rev, scriptId) => ({
    ...sampleScripts.find((item) => item.id === scriptId),
    content: scriptId === 201 ? "echo stored" : "print('stored')",
  }));
  const loadedDoc = t.mock.method(hub, "skillDocument", async () => {
    throw new Error("scripts must not load through the document endpoint");
  });
  const edited = t.mock.method(hub, "editSkill", async () => ({ status: "saved", skill: afterSave }));

  await mountSkills(t, client);

  await click(document.querySelector('button[aria-label="Preview check.sh"]'));
  assert.deepEqual(loaded.mock.calls[0].arguments, [1, 3, 201]);
  assert.equal(document.querySelector(".doc-preview-code").textContent, "echo stored");
  assert.match(document.querySelector(".doc-preview").textContent, /sh · 40 B/);
  await click(button("Close"));

  await click(document.querySelector('button[aria-label="Remove report.py"]'));
  assert.match(scriptsSection().textContent, /Removed/);
  assert.equal(button("Save").disabled, false);
  await click(document.querySelector('button[aria-label="Undo removing report.py"]'));
  assert.equal(button("Save").disabled, true);
  await click(document.querySelector('button[aria-label="Remove report.py"]'));

  await click(document.querySelector('button[aria-label="Replace check.sh"]'));
  await pickFiles(replaceScriptInput(), [fakeFile("check.ps1", "Write-Output new")]);
  assert.match(scriptsSection().textContent, /Replaced/);
  assert.deepEqual(scriptTypes(), ["pwsh", "python"]);
  await click(document.querySelector('button[aria-label="Preview check.ps1"]'));
  assert.equal(loaded.mock.callCount(), 1, "a draft script is previewed without calling the Hub");
  assert.equal(document.querySelector(".doc-preview-code").textContent, "Write-Output new");
  await click(button("Close"));

  await click(button("Save"));
  assert.deepEqual(edited.mock.calls[0].arguments[1].scripts, [{ name: "check.ps1", content: "Write-Output new" }]);
  assert.equal(loadedDoc.mock.callCount(), 0);
  assert.match(text(), /Saved - revision 4/);
});

test("saving a skill with unchanged scripts fetches their stored content first", async (t) => {
  const client = newClient(t);
  const withScripts = { ...activeSkill, script_count: 1, scripts: [sampleScripts[0]] };
  t.mock.method(hub, "skills", async () => [withScripts]);
  t.mock.method(hub, "skill", async () => withScripts);
  const fetched = t.mock.method(hub, "skillScript", async () => ({ ...sampleScripts[0], content: "echo stored" }));
  const edited = t.mock.method(hub, "editSkill", async () => ({ status: "saved", skill: withScripts }));

  await mountSkills(t, client);
  await setValue(document.getElementById("skill-instructions"), "Updated body.");
  await click(button("Save"));

  assert.deepEqual(fetched.mock.calls[0].arguments, [1, 3, 201]);
  assert.deepEqual(edited.mock.calls[0].arguments[1].scripts, [{ name: "check.sh", content: "echo stored" }]);
});

test("Hub script errors show under Scripts and clear when the script set changes", async (t) => {
  const client = newClient(t);
  t.mock.method(hub, "skills", async () => [activeSkill]);
  t.mock.method(hub, "skill", async () => activeSkill);
  t.mock.method(hub, "editSkill", async () => ({
    status: "invalid",
    fields: { scripts: ["run.sh is 20 KB. Each script must be 16 KB or smaller."] },
  }));

  await mountSkills(t, client);
  await pickFiles(addScriptInput(), [fakeFile("run.sh", "echo hi")]);
  await click(button("Save"));
  assert.match(scriptErrors(), /run\.sh is 20 KB/);

  await click(document.querySelector('button[aria-label="Remove run.sh"]'));
  assert.equal(scriptErrors(), "");
});

test("script reads keep Save honest: Save waits, Remove drops a late Replace, an unreadable file is reported", async (t) => {
  const client = newClient(t);
  const withScripts = { ...activeSkill, script_count: 1, scripts: [sampleScripts[0]] };
  t.mock.method(hub, "skills", async () => [withScripts]);
  t.mock.method(hub, "skill", async () => withScripts);
  const edited = t.mock.method(hub, "editSkill", async () => ({ status: "saved", skill: activeSkill }));
  t.mock.method(hub, "skillScript", async () => ({ ...sampleScripts[0], content: "echo stored" }));

  await mountSkills(t, client);

  // Save waits for a picked script that is still being read.
  const pending = slowFile("late.sh", "echo late");
  await startPick(addScriptInput(), [pending.file]);
  assert.equal(button("Save").disabled, true);
  assert.match(text(), /Reading files…/);
  await pending.finish();
  assert.equal(button("Save").disabled, false);
  assert.match(scriptsSection().textContent, /late\.sh/);

  // Remove drops a Replace whose read finishes afterwards.
  await click(document.querySelector('button[aria-label="Replace check.sh"]'));
  const slowReplace = slowFile("check.sh", "echo replacement");
  await startPick(replaceScriptInput(), [slowReplace.file]);
  await click(document.querySelector('button[aria-label="Remove check.sh"]'));
  await slowReplace.finish();
  assert.doesNotMatch(scriptsSection().textContent, /Replaced/);
  await click(button("Save"));
  assert.deepEqual(edited.mock.calls[0].arguments[1].scripts, [{ name: "late.sh", content: "echo late" }]);

  // A file that cannot be read shows an error and does not block Save.
  const locked = slowFile("locked.sh", "never read");
  await startPick(addScriptInput(), [locked.file]);
  await locked.fail(new Error("The file is locked"));
  assert.match(scriptErrors(), /Could not read locked\.sh: Error: The file is locked/);
  assert.doesNotMatch(text(), /Reading files…/);
});

test("changing scripts makes the conflict notice warn that Load latest discards them", async (t) => {
  const client = newClient(t);
  const serverLatest = { ...activeSkill, revision: 4, revision_id: 40, script_count: 1, scripts: [sampleScripts[0]] };
  t.mock.method(hub, "skills", async () => [activeSkill]);
  t.mock.method(hub, "skill", async () => activeSkill);
  t.mock.method(hub, "editSkill", async () => ({ status: "conflict", skill: serverLatest }));

  await mountSkills(t, client);
  await pickFiles(addScriptInput(), [fakeFile("draft.sh", "echo draft")]);
  await click(button("Save"));

  assert.match(text(), /Load latest will discard your unsaved text and draft script changes\./);
  await click(button("Load latest"));
  assert.match(scriptsSection().textContent, /check\.sh/);
  assert.doesNotMatch(scriptsSection().textContent, /draft\.sh/);
});

test("an archived skill shows read-only scripts that can still be previewed", async (t) => {
  const client = newClient(t);
  const archivedWithScripts = { ...archivedSkill, script_count: 1, scripts: [sampleScripts[0]] };
  t.mock.method(hub, "skills", async (archived) => (archived ? [archivedWithScripts] : []));
  t.mock.method(hub, "skill", async () => archivedWithScripts);
  t.mock.method(hub, "skillScript", async () => ({ ...sampleScripts[0], content: "echo archived" }));

  await mountSkills(t, client);
  await click(button("Archived"));

  assert.equal(addScriptInput(), null);
  assert.equal(document.querySelector('button[aria-label="Remove check.sh"]'), null);
  assert.equal(document.querySelector('button[aria-label="Replace check.sh"]'), null);
  assert.match(scriptsSection().textContent, /Scripts kept on Revision 2\./);
  await click(document.querySelector('button[aria-label="Preview check.sh"]'));
  assert.equal(document.querySelector(".doc-preview-code").textContent, "echo archived");
});

const scriptedSkill = { ...activeSkill, script_count: 1, scripts: [sampleScripts[0]] };
const trust = {
  id: 7, project_id: 1, project_name: "shop", script_name: "check.sh", sha256: "s1", created_at: 1700000000,
};
const otherTrust = { ...trust, id: 8, project_id: 2, project_name: "site" };
const trustSection = () => document.querySelector('section[aria-labelledby="script-trusts-heading"]');
const trustRows = () =>
  Array.from(trustSection()?.querySelectorAll(".doc-row") ?? [], (row) => row.textContent);
const revokeButton = (project) => document.querySelector(`button[aria-label="Revoke check.sh in ${project}"]`);

/** Mount the Skills page on one saved skill whose trusts come from `read`. */
async function mountWithTrusts(t, read, skill = scriptedSkill) {
  t.mock.method(hub, "skills", async (archived) => (archived === skill.archived ? [skill] : []));
  t.mock.method(hub, "skill", async () => skill);
  const listed = t.mock.method(hub, "skillScriptTrusts", read);
  const client = newClient(t);
  const unmount = await mountSkills(t, client);
  return { client, listed, unmount };
}

test("the editor lists the trusted scripts of a saved skill and reads them again when reopened", async (t) => {
  let trusts = [];
  const { client, listed, unmount } = await mountWithTrusts(t, async () => trusts);

  assert.deepEqual(listed.mock.calls[0].arguments, [1]);
  assert.equal(trustSection(), null, "hidden while nothing is trusted");

  await unmount();
  trusts = [trust, otherTrust];
  await mountSkills(t, client);

  assert.match(trustSection().textContent, /Always allowed/);
  assert.match(trustSection().textContent, /except in rooms that use legacy settings\./);
  assert.deepEqual(trustRows(), ["check.shshopRevoke", "check.shsiteRevoke"]);
});

test("a new unsaved skill does not read trusts", async (t) => {
  t.mock.method(hub, "skills", async () => []);
  const listed = t.mock.method(hub, "skillScriptTrusts", async () => [trust]);
  await mountSkills(t, newClient(t));
  await click(button("New skill"));

  assert.equal(listed.mock.callCount(), 0);
  assert.equal(trustSection(), null);
});

test("saving an edit reads the trusts again", async (t) => {
  let trusts = [trust];
  t.mock.method(hub, "editSkill", async () => {
    trusts = [];
    return { status: "saved", skill: { ...scriptedSkill, revision: 4, revision_id: 40 } };
  });
  t.mock.method(hub, "skillScript", async () => ({ ...sampleScripts[0], content: "echo stored" }));
  await mountWithTrusts(t, async () => trusts);
  assert.equal(trustRows().length, 1);

  await setValue(document.getElementById("skill-instructions"), "Updated body.");
  await click(button("Save"));

  assert.equal(trustSection(), null);
});

test("Revoke is disabled while pending, then the row goes away", async (t) => {
  let trusts = [trust, otherTrust];
  let finish;
  const revoked = t.mock.method(hub, "revokeSkillScriptTrust", () => new Promise((resolve) => {
    finish = () => {
      trusts = [otherTrust];
      resolve({});
    };
  }));
  await mountWithTrusts(t, async () => trusts);

  await click(revokeButton("shop"));
  assert.equal(revokeButton("shop").disabled, true);
  assert.equal(revokeButton("site").disabled, false);
  await act(async () => finish());

  assert.deepEqual(revoked.mock.calls[0].arguments, [7]);
  assert.deepEqual(trustRows(), ["check.shsiteRevoke"]);
});

test("a failed revoke keeps the row with an alert", async (t) => {
  t.mock.method(hub, "revokeSkillScriptTrust", async () => {
    throw new Error("Hub offline");
  });
  await mountWithTrusts(t, async () => [trust]);

  await click(revokeButton("shop"));

  assert.match(trustSection().querySelector('[role="alert"]').textContent, /Could not revoke:.*Hub offline/);
  assert.equal(revokeButton("shop").disabled, false);
  await click(button("Dismiss"));
  assert.equal(trustSection().querySelector('[role="alert"]'), null);
});

test("revoking a trust that is already gone only refreshes the list", async (t) => {
  let trusts = [trust, otherTrust];
  t.mock.method(hub, "revokeSkillScriptTrust", async () => {
    trusts = [otherTrust];
    throw new Error("Skill script trust #7 does not exist");
  });
  await mountWithTrusts(t, async () => trusts);

  await click(revokeButton("shop"));

  assert.deepEqual(trustRows(), ["check.shsiteRevoke"]);
  assert.equal(document.querySelector('[role="alert"]'), null);
});

test("a failed trust read shows an error, keeps the skill editable and can be retried", async (t) => {
  let reads = 0;
  await mountWithTrusts(t, async () => {
    if (++reads === 1) throw new Error("Hub offline");
    return [trust];
  });

  assert.match(
    trustSection().querySelector('[role="alert"]').textContent,
    /Could not load always allowed scripts:.*Hub offline/,
  );
  await setValue(document.getElementById("skill-instructions"), "Still editable.");
  assert.equal(button("Save").disabled, false);
  await click(button("Retry"));
  assert.equal(trustRows().length, 1);
  assert.equal(trustSection().querySelector('[role="alert"]'), null);
});

test("an archived skill can still revoke its trusts", async (t) => {
  const archived = { ...archivedSkill, script_count: 1, scripts: [sampleScripts[0]] };
  t.mock.method(hub, "skills", async (wanted) => (wanted ? [archived] : []));
  t.mock.method(hub, "skill", async () => archived);
  t.mock.method(hub, "skillScriptTrusts", async () => [trust]);
  await mountSkills(t, newClient(t));
  await click(button("Archived"));

  assert.equal(revokeButton("shop").disabled, false);
});

// The cached detail of an earlier visit, and what the Hub holds after an agent added a script.
const staleDetail = activeSkill;
const newerDetail = { ...activeSkill, revision: 4, revision_id: 40, script_count: 1, scripts: [sampleScripts[0]] };
const summaryOf = ({ instructions: _instructions, documents: _documents, scripts: _scripts, ...summary }) => summary;
const editorPane = () => document.querySelector(".split-detail");
const listButton = (name) =>
  Array.from(document.querySelectorAll(".split-items .list-item-btn")).find((item) => item.textContent.includes(name));

function clientWithStaleDetail(t) {
  const client = newClient(t);
  client.setQueryData(["skill", staleDetail.id], staleDetail);
  return client;
}

/** Edit and save the open skill, and return what `hub.editSkill` got. */
async function saveNewInstructions(t) {
  t.mock.method(hub, "skillScript", async () => ({ ...sampleScripts[0], content: "echo stored" }));
  const edited = t.mock.method(hub, "editSkill", async () => ({ status: "saved", skill: newerDetail }));
  await setValue(document.getElementById("skill-instructions"), "Updated body.");
  await click(button("Save"));
  assert.equal(edited.mock.callCount(), 1);
  const [, draft, baseRevisionId] = edited.mock.calls[0].arguments;
  return { scripts: draft.scripts, baseRevisionId };
}

const savedWithNewScript = { scripts: [{ name: "check.sh", content: "echo stored" }], baseRevisionId: 40 };

test("reopening the screen shows the revision that replaced the cached one", async (t) => {
  const client = clientWithStaleDetail(t);
  t.mock.method(hub, "skills", async () => [summaryOf(newerDetail)]);
  t.mock.method(hub, "skill", async () => newerDetail);

  await mountSkills(t, client);

  assert.match(editorPane().textContent, /Revision 4/);
  assert.match(scriptsSection().textContent, /check\.sh/);
});

test("saving a skill that was switched while closed keeps the script added since it was cached", async (t) => {
  const client = clientWithStaleDetail(t);
  let target = newerDetail;
  t.mock.method(hub, "skills", async () => [secondActiveSkill, summaryOf(target)]);
  t.mock.method(hub, "skill", async (id) => (id === target.id ? target : secondActiveSkill));
  t.mock.method(hub, "setSkillEnabled", async (_id, enabled) => {
    target = { ...target, enabled };
    return summaryOf(target);
  });

  await mountSkills(t, client);
  await click(listSwitch("Reply style"));
  await click(listButton("Reply style"));

  assert.deepEqual(await saveNewInstructions(t), savedWithNewScript);
});

test("switching the open skill before it is read again does not open the editor from the cache", async (t) => {
  const client = clientWithStaleDetail(t);
  let target = newerDetail;
  const read = Promise.withResolvers();
  t.mock.method(hub, "skills", async () => [summaryOf(target)]);
  t.mock.method(hub, "skill", () => read.promise);
  t.mock.method(hub, "setSkillEnabled", async (_id, enabled) => {
    target = { ...target, enabled };
    return summaryOf(target);
  });

  await mountSkills(t, client);
  await click(listSwitch("Reply style"));

  assert.match(editorPane().textContent, /Loading skill…/);
  assert.equal(document.getElementById("skill-instructions"), null);

  // The read started before the switch, so it still says the skill is on.
  await act(async () => read.resolve(newerDetail));

  assert.equal(editorSwitch().getAttribute("aria-checked"), "false");
  assert.deepEqual(await saveNewInstructions(t), savedWithNewScript);
});

test("a failed read of a cached skill shows Retry instead of the cached skill, also after a switch", async (t) => {
  const client = clientWithStaleDetail(t);
  let target = newerDetail;
  let reads = 0;
  t.mock.method(hub, "skills", async () => [summaryOf(target)]);
  t.mock.method(hub, "skill", async () => {
    if (++reads === 1) throw new Error("Hub offline");
    return target;
  });
  t.mock.method(hub, "setSkillEnabled", async (_id, enabled) => {
    target = { ...target, enabled };
    return summaryOf(target);
  });

  await mountSkills(t, client);
  await click(listSwitch("Reply style"));

  assert.match(editorPane().querySelector('[role="alert"]').textContent, /Could not load skill:.*Hub offline/);
  assert.equal(document.getElementById("skill-instructions"), null);

  await click(button("Retry"));

  assert.match(editorPane().textContent, /Revision 4/);
  assert.match(scriptsSection().textContent, /check\.sh/);
});

test("a created skill stays open in the editor after its first save", async (t) => {
  let saved = [];
  const created = { ...activeSkill, revision: 1, revision_id: 1, enabled: false };
  t.mock.method(hub, "skills", async () => saved);
  t.mock.method(hub, "skill", async () => created);
  t.mock.method(hub, "createSkill", async () => {
    saved = [summaryOf(created)];
    return { status: "saved", skill: created };
  });

  await mountSkills(t, newClient(t));
  await click(button("New skill"));
  await setValue(document.getElementById("skill-name"), created.name);
  await setValue(document.getElementById("skill-instructions"), created.instructions);
  await click(button("Save"));

  assert.match(text(), /Saved - revision 1/);
  assert.ok(button("Archive"), "the editor of the saved skill is open");
  assert.equal(button("Save").disabled, true);
  // linkedom does not report the value of a textarea that mounts filled, so read its size counter.
  assert.match(editorPane().textContent, /11 B \/ 32 KB/);
  assert.match(editorPane().textContent, /Revision 1/);
});
