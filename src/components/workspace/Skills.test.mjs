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

// Characterization of the screen and editor states.

const h2 = () => document.querySelector(".editor-head h2").textContent;
const chips = () => Array.from(document.querySelectorAll(".editor-head .chip"), (chip) => chip.textContent);
const footNote = () => document.querySelector(".editor-foot-actions .doc-foot-status, .editor-foot-actions > .muted.xs:not([role])");
const newSkillHint = () => document.querySelector(".editor-foot > span.muted.xs").textContent;
const editorAlert = () => document.querySelector(".split-detail > .skill-error-bar");
const savedAt = () => document.querySelector(".editor-head-meta > span.muted.xs");
const nameBox = () => document.getElementById("skill-name");
const instructionsBox = () => document.getElementById("skill-instructions");
const counterOf = (id) => document.getElementById(id).parentElement.querySelector(".field-count");
const toastText = () => document.querySelector(".toast-dock")?.textContent ?? null;
const rowNames = () => Array.from(document.querySelectorAll(".split-items .list-item-title"), (item) => item.textContent);
const currentRow = () => document.querySelector(".split-items [aria-current='true'] .list-item-title")?.textContent ?? null;
const listNote = () => document.querySelector(".split-list-empty")?.textContent ?? null;
const detailText = () => editorPane().textContent;
const searchBox = () => document.querySelector("input[type='search']");
const addDocumentInput = () => document.querySelector('input[aria-label="Add reference document file"]');
const hanging = () => new Promise(() => {});

/** Mount the screen on fixed active and archived lists, reading each detail from them. */
async function mountLibrary(t, active, archived = [], client = newClient(t)) {
  t.mock.method(hub, "skills", async (wanted) => (wanted ? archived : active));
  t.mock.method(hub, "skill", async (id) => [...active, ...archived].find((item) => item.id === id));
  await mountSkills(t, client);
  return client;
}

/** Serve the first list read and leave later ones running, so only cache writes change the list. */
function listReadOnce(t, skills) {
  const seen = new Set();
  t.mock.method(hub, "skills", (wanted) => {
    if (seen.has(wanted)) return hanging();
    seen.add(wanted);
    if (typeof skills === "function") return Promise.resolve(skills(wanted));
    return Promise.resolve(wanted ? [] : skills);
  });
}

test("a new skill opens as an empty draft with no switch and no Archive", async (t) => {
  await mountLibrary(t, [activeSkill]);
  await click(button("New skill"));

  assert.equal(h2(), "New skill");
  assert.deepEqual(chips(), ["Draft"]);
  assert.equal(document.querySelector(".editor-head-meta"), null);
  assert.doesNotMatch(document.querySelector(".editor-head").textContent, /Read-only/);
  assert.equal(button("Archive"), undefined);
  assert.equal(newSkillHint(), "");
  assert.equal(footNote(), null);
  assert.equal(button("Save").disabled, false);
  assert.equal(button("Discard changes").disabled, false);
  assert.equal(counterOf("skill-name").textContent, "0/80");
  assert.equal(counterOf("skill-description").textContent, "0/300");
  assert.equal(counterOf("skill-instructions").textContent, "0 B / 32 KB");
  assert.equal(descriptionBox().getAttribute("aria-describedby"), "skill-description-help");
  assert.equal(nameBox().getAttribute("placeholder"), "e.g. Concise status reply");
  assert.equal(instructionsBox().getAttribute("placeholder"), "Write Markdown instructions for agents…");
  assert.equal(button("New skill").getAttribute("aria-pressed"), "true");
  assert.deepEqual(rowNames(), ["Untitled skill", "Reply style"]);
  assert.equal(currentRow(), "Untitled skill");
  assert.match(document.querySelector(".split-items li").textContent, /Draft · unsaved/);
});

test("typing in a new skill marks it unsaved and Discard changes closes the draft", async (t) => {
  await mountLibrary(t, []);
  await click(button("New skill"));

  await setValue(descriptionBox(), "Use sometimes.");
  assert.equal(footNote().className, "doc-foot-status");
  assert.equal(footNote().textContent, "Unsaved changes");
  assert.ok(footNote().querySelector(".doc-foot-dot"));

  await click(button("Discard changes"));

  assert.equal(document.getElementById("skill-name"), null);
  assert.match(detailText(), /No skills yet/);
  assert.equal(button("New skill").getAttribute("aria-pressed"), null);
});

test("a picked file makes a new skill unsaved and its preview names the draft", async (t) => {
  await mountLibrary(t, []);
  await click(button("New skill"));
  await pickFiles(addDocumentInput(), [fakeFile("notes.md", "Note")]);

  assert.equal(footNote().textContent, "Unsaved changes");
  assert.match(detailText(), /Supported: \.md, \.txt, \.csv, \.json/, "a new skill has no next revision to name");
  await click(document.querySelector('button[aria-label="Preview notes.md"]'));
  assert.equal(document.querySelector(".doc-preview-foot").textContent, "Read-only previewNew skill · Draft");

  await setValue(nameBox(), "  My skill  ");
  assert.equal(document.querySelector(".doc-preview-foot").textContent, "Read-only previewMy skill · Draft");
  await act(async () => {
    window.dispatchEvent(Object.assign(new window.Event("keydown", { bubbles: true }), { key: "Escape" }));
  });
  assert.equal(document.querySelector(".doc-preview"), null);
});

test("a preview of a saved skill is named after the saved skill, not the draft", async (t) => {
  t.mock.method(hub, "skillScript", async () => ({ ...sampleScripts[0], content: "echo stored" }));
  await mountLibrary(t, [{ ...activeSkill, script_count: 1, scripts: [sampleScripts[0]] }]);
  await setValue(nameBox(), "Other name");
  await click(document.querySelector('button[aria-label="Preview check.sh"]'));

  assert.equal(document.querySelector(".doc-preview-foot").textContent, "Read-only previewReply style · Revision 3");
});

test("a new skill with field errors asks to fix them until each field is edited", async (t) => {
  t.mock.method(hub, "createSkill", async () => ({
    status: "invalid",
    fields: { name: "Bad name", description: "Bad description", instructions: "Bad instructions" },
  }));
  await mountLibrary(t, []);
  await click(button("New skill"));
  await click(button("Save"));

  assert.equal(newSkillHint(), "Fix the highlighted fields to save.");
  assert.equal(nameBox().getAttribute("aria-describedby"), "skill-name-err");
  assert.equal(descriptionBox().getAttribute("aria-describedby"), "skill-description-help skill-description-err");
  assert.equal(instructionsBox().getAttribute("aria-describedby"), "skill-instructions-err");
  for (const id of ["skill-name", "skill-description", "skill-instructions"]) {
    assert.equal(document.getElementById(`${id}-err`).getAttribute("role"), "alert");
    assert.equal(document.getElementById(id).getAttribute("aria-invalid"), "true");
    assert.match(document.getElementById(id).className, / field-invalid$/);
  }

  await setValue(nameBox(), "Good");
  assert.equal(document.getElementById("skill-name-err"), null);
  assert.equal(nameBox().getAttribute("aria-invalid"), null);
  assert.equal(newSkillHint(), "Fix the highlighted fields to save.");
  await setValue(descriptionBox(), "Good");
  assert.equal(document.getElementById("skill-description-err"), null);
  assert.equal(newSkillHint(), "Fix the highlighted fields to save.");
  await setValue(instructionsBox(), "Good");
  assert.equal(newSkillHint(), "");
});

test("a rejected file in a new skill also asks to fix the highlighted fields", async (t) => {
  await mountLibrary(t, []);
  await click(button("New skill"));
  await pickFiles(addScriptInput(), [fakeFile("tool.exe", "x")]);

  assert.equal(newSkillHint(), "Fix the highlighted fields to save.");
  assert.equal(footNote(), null);
});

test("Hub document errors count as draft errors and show under Reference documents", async (t) => {
  t.mock.method(hub, "createSkill", async () => ({ status: "invalid", fields: { documents: ["Too many documents"] } }));
  await mountLibrary(t, []);
  await click(button("New skill"));
  await click(button("Save"));

  assert.equal(document.querySelector("section[aria-labelledby='docs-heading'] .doc-errors").textContent, "Too many documents");
  assert.equal(scriptErrors(), "");
  assert.equal(newSkillHint(), "Fix the highlighted fields to save.");
});

test("the name and instructions counters flag text over the limit", async (t) => {
  await mountLibrary(t, [activeSkill]);

  await setValue(nameBox(), ` ${"x".repeat(81)} `);
  assert.equal(counterOf("skill-name").textContent, "81/80");
  assert.equal(counterOf("skill-name").className, "field-count is-err");
  assert.equal(nameBox().getAttribute("aria-invalid"), "true");
  assert.equal(nameBox().className, "field field-invalid");
  assert.equal(nameBox().getAttribute("aria-describedby"), null);
  assert.equal(button("Save").disabled, false, "the Hub decides what is too long");

  await setValue(nameBox(), "x".repeat(80));
  assert.equal(counterOf("skill-name").className, "field-count");
  assert.equal(nameBox().className, "field");

  await setValue(instructionsBox(), "é".repeat(16385));
  assert.equal(counterOf("skill-instructions").textContent, "32.0 KB / 32 KB");
  assert.equal(counterOf("skill-instructions").className, "field-count is-err");
  assert.equal(instructionsBox().getAttribute("aria-invalid"), "true");
  assert.equal(instructionsBox().className, "field mono editor-code field-invalid");
  await setValue(instructionsBox(), "x".repeat(32 * 1024));
  assert.equal(instructionsBox().getAttribute("aria-invalid"), null);
  assert.equal(descriptionBox().className, "field field-desc");
});

test("only real changes to a saved skill count as unsaved", async (t) => {
  await mountLibrary(t, [activeSkill]);
  assert.match(savedAt().textContent, /^Saved · /);
  assert.equal(footNote(), null);
  assert.deepEqual(chips(), ["Revision 3"]);

  await setValue(nameBox(), "  Reply style  ");
  await setValue(descriptionBox(), ` ${activeSkill.description} `);
  assert.equal(button("Save").disabled, true);
  assert.equal(footNote(), null);
  assert.ok(savedAt());

  await setValue(instructionsBox(), "Be concise. ");
  assert.equal(button("Save").disabled, false);
  assert.equal(button("Discard changes").disabled, false);
  assert.equal(footNote().className, "doc-foot-status");
  assert.equal(footNote().textContent, "Unsaved changes");
  assert.ok(footNote().querySelector(".doc-foot-dot"));
  assert.equal(savedAt(), null);

  await setValue(nameBox(), "Renamed draft");
  assert.equal(h2(), "Reply style", "the title follows the saved name");
});

test("Discard changes puts back the saved text and files and drops the errors", async (t) => {
  let fail = true;
  t.mock.method(hub, "editSkill", async () => {
    if (!fail) return { status: "invalid", fields: { name: "Bad name" } };
    fail = false;
    throw new Error("Hub offline");
  });
  await mountLibrary(t, [activeSkill]);
  await setValue(nameBox(), "Draft name");
  await setValue(instructionsBox(), "Draft body");
  await pickFiles(addDocumentInput(), [fakeFile("notes.md", "Note"), fakeFile("x.png", "x")]);
  await click(button("Save"));
  assert.ok(editorAlert());

  await click(button("Discard changes"));

  assert.equal(editorAlert(), null);
  assert.equal(nameBox().value, "Reply style");
  assert.equal(instructionsBox().value, "Be concise.");
  assert.doesNotMatch(detailText(), /notes\.md/);
  assert.equal(document.querySelector(".doc-errors"), null);
  assert.equal(button("Save").disabled, true);

  await setValue(nameBox(), "Draft name");
  await click(button("Save"));
  assert.equal(document.getElementById("skill-name-err").textContent, "Bad name");
  await click(button("Discard changes"));
  assert.equal(document.getElementById("skill-name-err"), null);
});

test("a failed save shows the error, keeps the draft, and the next try clears it", async (t) => {
  const pending = Promise.withResolvers();
  let calls = 0;
  t.mock.method(hub, "editSkill", () => {
    calls += 1;
    return calls < 3 ? Promise.reject(new Error("Hub offline")) : pending.promise;
  });
  await mountLibrary(t, [activeSkill]);
  await setValue(instructionsBox(), "Draft body");
  await click(button("Save"));

  assert.equal(editorAlert().getAttribute("role"), "alert");
  assert.equal(editorAlert().className, "row skill-error-bar");
  assert.equal(editorAlert().querySelector(".small.err").textContent, "Error: Hub offline");
  assert.equal(instructionsBox().value, "Draft body");
  assert.equal(button("Save").disabled, false);

  await click(button("Dismiss"));
  assert.equal(editorAlert(), null);

  await click(button("Save"));
  assert.ok(editorAlert());
  await click(button("Save"));
  assert.equal(editorAlert(), null, "a new try clears the error before it settles");
});

test("a running save disables the write buttons, ignores another click and sends what was there", async (t) => {
  const pending = Promise.withResolvers();
  const withDocs = { ...activeSkill, document_count: 1, documents: [sampleDocs[0]] };
  t.mock.method(hub, "skillDocument", async () => ({ ...sampleDocs[0], content: "stored" }));
  const edited = t.mock.method(hub, "editSkill", () => pending.promise);
  await mountLibrary(t, [withDocs]);
  await setValue(instructionsBox(), "Sent body");

  await click(button("Save"));

  assert.equal(button("Save").disabled, true);
  assert.equal(button("Discard changes").disabled, true);
  assert.equal(button("Archive").disabled, true);
  assert.equal(button("Add document").disabled, true);
  assert.equal(button("Add script").disabled, true);
  assert.equal(document.querySelector('button[aria-label="Remove release-template.md"]').disabled, true);
  assert.equal(nameBox().hasAttribute("readOnly") || Boolean(nameBox().readOnly), false);
  await click(button("Save"));
  assert.equal(edited.mock.callCount(), 1);
  await setValue(instructionsBox(), "Typed while saving");

  await act(async () => pending.resolve({
    status: "saved",
    skill: { ...withDocs, revision: 4, revision_id: 40, instructions: "Sent body" },
  }));

  assert.equal(edited.mock.calls[0].arguments[1].instructions, "Sent body");
  assert.equal(instructionsBox().value, "Sent body");
  assert.equal(button("Archive").disabled, false);
  assert.equal(button("Save").disabled, true);
});

test("a save that finishes after its editor closed changes nothing", async (t) => {
  const pending = Promise.withResolvers();
  t.mock.method(hub, "editSkill", () => pending.promise);
  await mountLibrary(t, [activeSkill], [archivedSkill]);
  await setValue(instructionsBox(), "Sent body");
  await click(button("Save"));
  await click(button("Archived"));

  await act(async () => pending.resolve({ status: "saved", skill: { ...activeSkill, revision: 4 } }));

  assert.equal(toastText(), null);
  assert.equal(h2(), "Legacy standup");
});

test("closing the editor while stored files are read does not send the save", async (t) => {
  const pending = Promise.withResolvers();
  t.mock.method(hub, "skillDocument", () => pending.promise);
  const edited = t.mock.method(hub, "editSkill", async () => ({ status: "saved", skill: activeSkill }));
  await mountLibrary(t, [{ ...activeSkill, document_count: 1, documents: [sampleDocs[0]] }], [archivedSkill]);
  await setValue(instructionsBox(), "Sent body");
  await click(button("Save"));
  await click(button("Archived"));

  await act(async () => pending.resolve({ ...sampleDocs[0], content: "stored" }));

  assert.equal(edited.mock.callCount(), 0);
});

test("a save that cannot read a stored file shows the error and sends nothing", async (t) => {
  t.mock.method(hub, "skillDocument", async () => {
    throw new Error("Blob missing");
  });
  const edited = t.mock.method(hub, "editSkill", async () => ({ status: "saved", skill: activeSkill }));
  await mountLibrary(t, [{ ...activeSkill, document_count: 1, documents: [sampleDocs[0]] }]);
  await setValue(instructionsBox(), "Sent body");

  await click(button("Save"));

  assert.match(editorAlert().textContent, /Error: Blob missing/);
  assert.equal(edited.mock.callCount(), 0);
  assert.equal(button("Save").disabled, false);
});

const conflictLatest = { ...activeSkill, revision: 4, revision_id: 40, instructions: "Server body." };
const notice = () => document.querySelector(".split-detail > .notice");

test("a conflict names both kinds of draft file changes and leaves the footer note unmarked", async (t) => {
  t.mock.method(hub, "editSkill", async () => ({ status: "conflict", skill: conflictLatest }));
  await mountLibrary(t, [activeSkill]);
  await pickFiles(addDocumentInput(), [fakeFile("notes.md", "Note")]);
  await pickFiles(addScriptInput(), [fakeFile("run.sh", "echo")]);

  await click(button("Save"));

  assert.equal(notice().getAttribute("role"), "alert");
  assert.equal(
    notice().querySelector(".small").textContent,
    "This skill changed since you opened it. It is now revision 4. Your draft is kept. Load latest will discard your unsaved text and draft document and script changes.",
  );
  assert.equal(
    footNote().textContent,
    "Unsaved changes · Copy your draft if you need it, then load the latest revision to continue.",
  );
  assert.equal(footNote().className, "muted xs");
  assert.equal(footNote().querySelector(".doc-foot-dot"), null);
  assert.equal(savedAt(), null);
  assert.equal(h2(), "Reply style");
  assert.deepEqual(chips(), ["Revision 3"]);
});

test("a conflict with only text changes says the draft changes are discarded", async (t) => {
  t.mock.method(hub, "editSkill", async () => ({ status: "conflict", skill: conflictLatest }));
  await mountLibrary(t, [activeSkill]);
  await setValue(instructionsBox(), "Draft body");

  await click(button("Save"));

  assert.match(notice().textContent, /Your draft is kept\. Load latest will discard your unsaved draft changes\./);
});

test("Copy my draft copies the text and reports success or failure", async (t) => {
  t.mock.method(hub, "editSkill", async () => ({ status: "conflict", skill: conflictLatest }));
  await mountLibrary(t, [activeSkill]);
  await setValue(nameBox(), "  Draft name  ");
  await setValue(descriptionBox(), "   ");
  await setValue(instructionsBox(), " Draft body ");
  await click(button("Save"));

  const original = Object.getOwnPropertyDescriptor(globalThis, "navigator");
  t.after(() => Object.defineProperty(globalThis, "navigator", original));
  const useClipboard = (clipboard) =>
    Object.defineProperty(globalThis, "navigator", { configurable: true, value: { clipboard } });

  useClipboard(undefined);
  await click(button("Copy my draft"));
  assert.equal(editorAlert().querySelector(".err").textContent, "Clipboard is unavailable in this window.");

  useClipboard({ writeText: async () => Promise.reject(new Error("denied")) });
  await click(button("Copy my draft"));
  assert.equal(editorAlert().querySelector(".err").textContent, "Could not copy draft: Error: denied");
  assert.ok(button("Copy my draft"));

  const copied = [];
  useClipboard({ writeText: async (value) => void copied.push(value) });
  await click(button("Copy my draft"));
  assert.deepEqual(copied, ["Draft name\n\n Draft body "]);
  assert.equal(editorAlert(), null);
  assert.ok(button("Draft copied"));

  // Loading the latest and colliding again starts with an uncopied draft.
  await click(button("Load latest"));
  assert.equal(notice(), null);
  await setValue(instructionsBox(), "Second draft");
  await click(button("Save"));
  assert.ok(button("Copy my draft"));
  assert.equal(button("Draft copied"), undefined);
});

test("the conflict buttons are disabled while an archive runs", async (t) => {
  t.mock.method(hub, "editSkill", async () => ({ status: "conflict", skill: conflictLatest }));
  t.mock.method(hub, "archiveSkill", hanging);
  await mountLibrary(t, [activeSkill]);
  await setValue(instructionsBox(), "Draft body");
  await click(button("Save"));
  assert.equal(button("Load latest").disabled, false);

  await click(button("Archive"));

  assert.equal(button("Load latest").disabled, true);
  assert.equal(button("Copy my draft").disabled, true);
  assert.equal(button("Discard changes").disabled, true);
});

for (const action of ["Load latest", "Discard changes"]) {
  test(`${action} during a conflict moves the latest revision to the top of the list`, async (t) => {
    listReadOnce(t, [secondActiveSkill, activeSkill]);
    t.mock.method(hub, "skill", async () => activeSkill);
    t.mock.method(hub, "editSkill", async () => ({ status: "conflict", skill: { ...conflictLatest, name: "Renamed" } }));
    const client = newClient(t);
    await mountSkills(t, client);
    await click(listButton("Reply style"));
    await setValue(instructionsBox(), "Draft body");
    await click(button("Save"));

    await click(button(action));

    assert.deepEqual(rowNames(), ["Renamed", "Code review"]);
    assert.equal(h2(), "Renamed");
    assert.equal(client.getQueryData(["skill", 1]).revision, 4);
    assert.equal(toastText(), null);
  });
}

test("Load latest on a skill archived meanwhile takes it out of the active list", async (t) => {
  listReadOnce(t, [activeSkill, secondActiveSkill]);
  t.mock.method(hub, "skill", async (id) => (id === 1 ? activeSkill : secondActiveSkill));
  t.mock.method(hub, "editSkill", async () => ({ status: "conflict", skill: { ...conflictLatest, archived: true } }));
  const client = newClient(t);
  await mountSkills(t, client);
  await click(listButton("Reply style"));
  await setValue(instructionsBox(), "Draft body");
  await click(button("Save"));

  await click(button("Load latest"));

  assert.deepEqual(rowNames(), ["Code review"]);
  assert.deepEqual(client.getQueryData(["skills", false]).map((item) => item.id), [3]);
});

test("a save moves the skill to the top of the list and counts its files", async (t) => {
  listReadOnce(t, [secondActiveSkill, activeSkill]);
  t.mock.method(hub, "skill", async () => activeSkill);
  const { document_count: _documents, script_count: _scripts, ...bare } = activeSkill;
  t.mock.method(hub, "editSkill", async () => ({
    status: "saved",
    skill: { ...bare, revision: 4, revision_id: 40, documents: [sampleDocs[0]], scripts: sampleScripts },
  }));
  await mountSkills(t, newClient(t));
  await click(listButton("Reply style"));
  await setValue(instructionsBox(), "Updated body.");

  await click(button("Save"));

  assert.deepEqual(rowNames(), ["Reply style", "Code review"]);
  assert.match(listButton("Reply style").textContent, /Revision 4 · 1 document · 2 scripts · edited/);
  assert.equal(currentRow(), "Reply style");
});

test("archiving drops the skill from the list, says so and opens the next one", async (t) => {
  listReadOnce(t, [activeSkill, secondActiveSkill]);
  t.mock.method(hub, "skill", async (id) => (id === 1 ? activeSkill : secondActiveSkill));
  const archived = t.mock.method(hub, "archiveSkill", async () => ({
    ...summaryOf(activeSkill), archived: true, revision: 9, updated_at: 1734800000,
  }));
  const client = newClient(t);
  await mountSkills(t, client);
  await click(listButton("Reply style"));

  await click(button("Archive"));

  assert.deepEqual(archived.mock.calls[0].arguments, [1]);
  assert.equal(toastText(), "✓ Skill archived");
  assert.deepEqual(rowNames(), ["Code review"]);
  assert.equal(h2(), "Code review");
  const cached = client.getQueryData(["skill", 1]);
  assert.deepEqual([cached.archived, cached.revision, cached.updated_at], [true, 3, 1734800000]);
});

test("a failed or running archive keeps the skill open", async (t) => {
  const pending = Promise.withResolvers();
  const archived = t.mock.method(hub, "archiveSkill", () => pending.promise);
  await mountLibrary(t, [activeSkill]);

  await click(button("Archive"));
  assert.equal(button("Archive").disabled, true);
  await click(button("Archive"));
  assert.equal(archived.mock.callCount(), 1);

  await act(async () => pending.reject(new Error("Hub offline")));

  assert.match(editorAlert().textContent, /Error: Hub offline/);
  assert.equal(button("Archive").disabled, false);
  assert.equal(h2(), "Reply style");
  assert.equal(toastText(), null);
});

test("an archive that finishes after its editor closed changes nothing", async (t) => {
  const pending = Promise.withResolvers();
  t.mock.method(hub, "archiveSkill", () => pending.promise);
  await mountLibrary(t, [activeSkill], [archivedSkill]);
  await click(button("Archive"));
  await click(button("Archived"));

  await act(async () => pending.resolve({ ...summaryOf(activeSkill), archived: true }));

  assert.equal(toastText(), null);
});

test("an archived skill is marked read-only and a failed restore stays there", async (t) => {
  const pending = Promise.withResolvers();
  t.mock.method(hub, "restoreSkill", () => pending.promise);
  await mountLibrary(t, [], [{ ...archivedSkill, proposed_by: "Codex" }]);
  await click(button("Archived"));

  assert.deepEqual(chips(), ["Revision 2", "Archived", "Proposed by Codex"]);
  assert.match(document.querySelector(".editor-head").textContent, /Read-only$/);
  assert.equal(document.querySelector(".editor-head-meta"), null);
  assert.equal(nameBox().className, "field field-readonly");
  assert.equal(descriptionBox().className, "field field-desc field-readonly");
  assert.equal(instructionsBox().className, "field mono editor-code field-readonly");
  assert.equal(button("Archive"), undefined);
  assert.equal(button("Discard changes"), undefined);

  await click(button("Restore"));
  assert.equal(button("Restore").disabled, true);
  await act(async () => pending.reject(new Error("Hub offline")));

  assert.match(editorAlert().textContent, /Error: Hub offline/);
  assert.equal(button("Restore").disabled, false);
  assert.equal(button("Archived").getAttribute("aria-pressed"), "true");
});

test("restoring drops the skill from Archived and opens it under Active", async (t) => {
  let restored = false;
  listReadOnce(t, (wanted) => (wanted ? [archivedSkill] : [activeSkill]));
  t.mock.method(hub, "skill", async (id) => (id === 1 ? activeSkill : { ...archivedSkill, archived: !restored }));
  t.mock.method(hub, "restoreSkill", async () => {
    restored = true;
    return { ...summaryOf(archivedSkill), archived: false };
  });
  const client = newClient(t);
  await mountSkills(t, client);
  await click(button("Archived"));

  await click(button("Restore"));

  assert.equal(toastText(), "✓ Skill restored");
  assert.equal(button("Active").getAttribute("aria-pressed"), "true");
  assert.equal(button("Archived").getAttribute("aria-pressed"), "false");
  assert.deepEqual(client.getQueryData(["skills", true]), []);
});

test("a toast goes away after 1.5 seconds and a newer one restarts the time", async (t) => {
  let current = activeSkill;
  t.mock.method(hub, "setSkillEnabled", async (_id, enabled) => {
    current = { ...current, enabled };
    return summaryOf(current);
  });
  t.mock.method(hub, "skills", async () => [current]);
  t.mock.method(hub, "skill", async () => current);
  await mountSkills(t, newClient(t));
  const wait = (ms) => act(() => new Promise((resolve) => setTimeout(resolve, ms)));

  await click(listSwitch("Reply style"));
  assert.equal(document.querySelector(".toast-dock").getAttribute("aria-live"), "polite");
  assert.equal(document.querySelector(".toast-dock").getAttribute("role"), "status");
  await wait(900);
  await click(editorSwitch());
  await wait(900);
  assert.ok(toastText(), "the second toast has its own 1.5 seconds");
  await wait(900);
  assert.equal(toastText(), null);
});

test("a second toast with the same text gets its own 1.5 seconds", async (t) => {
  listReadOnce(t, [activeSkill, secondActiveSkill]);
  t.mock.method(hub, "skill", async (id) => (id === 1 ? activeSkill : secondActiveSkill));
  t.mock.method(hub, "archiveSkill", async (id) => ({
    ...summaryOf(id === 1 ? activeSkill : secondActiveSkill), archived: true,
  }));
  await mountSkills(t, newClient(t));
  const wait = (ms) => act(() => new Promise((resolve) => setTimeout(resolve, ms)));

  await click(button("Archive"));
  await wait(900);
  await click(button("Archive"));
  assert.deepEqual(rowNames(), []);
  await wait(900);
  assert.equal(toastText(), "✓ Skill archived", "the second toast has its own 1.5 seconds");
  await wait(900);
  assert.equal(toastText(), null);
});

test("the next switch request clears the last switch error", async (t) => {
  let calls = 0;
  t.mock.method(hub, "setSkillEnabled", () => (++calls === 1 ? Promise.reject(new Error("Hub offline")) : hanging()));
  await mountLibrary(t, [activeSkill]);
  await click(listSwitch("Reply style"));
  assert.ok(document.querySelector(".split-list .skill-error-bar"));

  await click(listSwitch("Reply style"));

  assert.equal(document.querySelector(".split-list .skill-error-bar"), null);
});

test("switching filters drops the selection and relabels the list", async (t) => {
  await mountLibrary(t, [activeSkill, secondActiveSkill], [archivedSkill]);
  const aside = () => document.querySelector("aside.split-list");
  await click(listButton("Code review"));
  assert.equal(currentRow(), "Code review");
  assert.equal(aside().getAttribute("aria-label"), "Skills list");
  assert.equal(searchBox().getAttribute("placeholder"), "Search skills…");
  assert.equal(searchBox().getAttribute("aria-label"), "Search skills");

  await click(button("Archived"));
  assert.equal(aside().getAttribute("aria-label"), "Archived skills list");
  assert.equal(searchBox().getAttribute("placeholder"), "Search archived…");
  assert.equal(searchBox().getAttribute("aria-label"), "Search archived skills");
  assert.equal(currentRow(), "Legacy standup");
  assert.equal(document.querySelector(".skill-list-row").className, "skill-list-row");
  assert.equal(document.querySelector(".split-items button[role='switch']"), null);

  await click(button("Active"));
  assert.equal(currentRow(), "Reply style");
  assert.equal(document.querySelectorAll(".skill-list-row")[0].className, "skill-list-row");
  assert.equal(document.querySelectorAll(".skill-list-row")[1].className, "skill-list-row is-off");

  await click(button("Archived"));
  await click(button("New skill"));
  assert.equal(button("Active").getAttribute("aria-pressed"), "true");
  assert.equal(currentRow(), "Untitled skill");
  await click(listButton("Reply style"));
  assert.equal(h2(), "Reply style");
});

test("search ignores case and outer spaces and can match nothing", async (t) => {
  await mountLibrary(t, [activeSkill, secondActiveSkill]);

  await setValue(searchBox(), "  CODE ");
  assert.deepEqual(rowNames(), ["Code review"]);
  assert.equal(listNote(), null);
  assert.equal(h2(), "Code review", "with no picked skill the first match is shown");

  await setValue(searchBox(), "nothing");
  assert.equal(listNote(), "No matching skills.");
  assert.equal(document.querySelector(".split-items"), null);
  assert.match(detailText(), /^No matching skills\.$/);
  assert.equal(searchBox().disabled, false);

  await click(button("New skill"));
  assert.equal(listNote(), null);
  assert.deepEqual(rowNames(), ["Untitled skill"]);
});

test("the list and the editor show loading until the list is read", async (t) => {
  t.mock.method(hub, "skills", hanging);
  await mountSkills(t, newClient(t));

  assert.equal(listNote(), "Loading skills…");
  assert.equal(document.querySelector(".split-list-empty").className, "muted small split-list-empty");
  assert.equal(detailText(), "Loading skills…");
  assert.equal(searchBox().disabled, true);
});

test("a failed list read can be retried from the list", async (t) => {
  let reads = 0;
  t.mock.method(hub, "skills", async () => {
    if (++reads === 1) throw new Error("Hub offline");
    return [activeSkill];
  });
  t.mock.method(hub, "skill", async () => activeSkill);
  await mountSkills(t, newClient(t));

  const failure = document.querySelector(".split-list-empty");
  assert.equal(failure.getAttribute("role"), "alert");
  assert.equal(failure.querySelector(".err").textContent, "Could not load skills: Error: Hub offline");
  assert.equal(editorPane().querySelector(".empty-state").getAttribute("role"), "alert");

  await click(failure.querySelector("button"));

  assert.equal(listNote(), null);
  assert.equal(h2(), "Reply style");
});

test("empty lists say so, and the empty library offers a first skill", async (t) => {
  await mountLibrary(t, [], []);

  assert.equal(listNote(), "No active skills yet.");
  assert.equal(searchBox().disabled, true);
  await click(button("Archived"));
  assert.equal(listNote(), "No archived skills.");
  assert.equal(detailText(), "No archived skills.");

  await click(button("Active"));
  await click(editorPane().querySelector(".empty-state button"));

  assert.equal(h2(), "New skill");
  assert.equal(listNote(), null);
});

for (const [what, edit] of [
  ["the name", () => setValue(nameBox(), "Changed")],
  ["the description", () => setValue(descriptionBox(), "Changed")],
  ["the instructions", () => setValue(instructionsBox(), "Changed")],
  ["a file", () => pickFiles(addDocumentInput(), [fakeFile("notes.md", "Note")])],
]) {
  test(`changing ${what} keeps the skill open when search hides it`, async (t) => {
    await mountLibrary(t, [activeSkill, secondActiveSkill]);
    await edit();

    await setValue(searchBox(), "review");

    assert.equal(h2(), "Reply style");
    assert.deepEqual(rowNames(), ["Code review"]);
    assert.equal(currentRow(), null);
  });
}

test("a saved skill without a description points its field at the switch hint and any error", async (t) => {
  const bare = { ...secondActiveSkill, description: "" };
  t.mock.method(hub, "editSkill", async () => ({ status: "invalid", fields: { description: "Required" } }));
  await mountLibrary(t, [bare]);

  assert.equal(descriptionBox().getAttribute("aria-describedby"), "skill-description-help skill-switch-hint");
  assert.equal(editorSwitch().getAttribute("aria-describedby"), "skill-switch-hint");
  assert.equal(editorSwitch().getAttribute("aria-label"), "Turn on Code review");

  await setValue(nameBox(), "Changed");
  await click(button("Save"));

  assert.equal(
    descriptionBox().getAttribute("aria-describedby"),
    "skill-description-help skill-description-err skill-switch-hint",
  );
});
