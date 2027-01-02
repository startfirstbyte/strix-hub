// Locks what Room and its header show around the chat, and what the chat's events read again. Run: npm test.
import assert from "node:assert/strict";
import { test } from "node:test";
import { notifyManager, QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { parseHTML } from "linkedom";
import { act, createElement } from "react";
import { createServer } from "vite";

/**
 * Renders Room "demo". `answers` maps "METHOD path" to a value or a function; an Error is thrown.
 * Anything else answers an empty list.
 */
async function renderRoom(t, answers = {}, { width = 1200, stored = new Map() } = {}) {
  const { window, document } = parseHTML("<html><body><div id='header'></div><div id='root'></div></body></html>");
  document.oninput = null;
  const rootEl = document.getElementById("root");
  const header = document.getElementById("header");
  Object.assign(window.HTMLElement.prototype, { scrollIntoView() {}, getBoundingClientRect: () => ({ left: 0, right: width }) });
  // The virtualized timeline needs a viewport and row heights to mount rows.
  Object.defineProperties(window.HTMLElement.prototype, {
    offsetHeight: { configurable: true, get: () => 40 },
    offsetWidth: { configurable: true, get: () => 600 },
    clientHeight: { configurable: true, get: () => 800 },
  });
  Object.defineProperty(rootEl, "clientWidth", { get: () => width });
  window.matchMedia = () => ({ matches: true });
  const globals = {
    window, document, IS_REACT_ACT_ENVIRONMENT: true,
    ResizeObserver: class { observe() {} unobserve() {} disconnect() {} },
    getComputedStyle: () => ({ minWidth: "320px", getPropertyValue: () => "" }),
    localStorage: {
      getItem: (key) => stored.get(key) ?? null,
      setItem: (key, value) => stored.set(key, value),
      removeItem: (key) => stored.delete(key),
    },
  };
  let unmount = async () => {};
  t.after(() => unmount());
  for (const [name, value] of Object.entries(globals)) {
    const descriptor = Object.getOwnPropertyDescriptor(globalThis, name);
    Object.defineProperty(globalThis, name, { configurable: true, writable: true, value });
    t.after(() => {
      if (descriptor) Object.defineProperty(globalThis, name, descriptor);
      else delete globalThis[name];
    });
  }
  const calls = [];
  const known = { "GET /rooms/demo/env": null, ...answers };
  window.__TAURI_INTERNALS__ = {
    convertFileSrc: () => "about:blank",
    async invoke(_command, { method, path }) {
      const key = `${method} ${path}`;
      calls.push(key);
      const found = key in known ? known[key] : [];
      const answer = typeof found === "function" ? found() : found;
      if (answer instanceof Error) throw answer.message;
      return answer;
    },
  };
  const server = await createServer({
    configFile: false,
    optimizeDeps: { noDiscovery: true },
    server: { middlewareMode: true, watch: null, ws: false },
  });
  t.after(() => server.close());
  const { default: Room } = await server.ssrLoadModule("/src/components/workspace/Room.tsx");
  const { createRoot } = await import("react-dom/client");
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  const root = createRoot(rootEl);
  notifyManager.setScheduler(queueMicrotask);
  t.after(() => notifyManager.setScheduler((callback) => setTimeout(callback, 0)));
  unmount = async () => {
    await act(async () => root.unmount());
    client.clear();
  };
  await act(async () => root.render(createElement(QueryClientProvider, { client },
    createElement(Room, { code: "demo", header, onOpenConnections() {} }),
  )));

  return {
    window, document, rootEl, header, calls, client,
    chat: () => rootEl.querySelector(".room"),
    find: (label) => document.querySelector(`[aria-label="${label}"]`),
    click: (node) => act(async () => node.click()),
    button: (text) => [...document.querySelectorAll("button")].find((node) => node.textContent.trim() === text),
    /** The requests `action` caused. */
    async requests(action) {
      const start = calls.length;
      await action();
      return calls.slice(start);
    },
    reload: (key) => act(async () => { await client.refetchQueries({ queryKey: ["room", "demo", key] }); }),
  };
}

const detail = (room = {}, rest = {}) => ({
  room: { name: "Demo", folder: "/repo/strix", project: "strix", permission_mode: "auto", ...room },
  members: [],
  ...rest,
});
const env = (fields = {}) => ({ git: { branch: "main" }, prs: [], members: [], agents: 0, agents_connected: 0, ...fields });

test("a room that cannot be read shows only why", async (t) => {
  const room = await renderRoom(t, { "GET /rooms/demo": new Error("No such room") });
  assert.equal(room.rootEl.innerHTML, '<div class="empty"><p class="err">No such room</p></div>');
  assert.equal(room.header.innerHTML, "");
});

test("failed reads are listed over the chat, and the room stays on screen", async (t) => {
  let fail = false;
  const room = await renderRoom(t, {
    "GET /rooms/demo": () => (fail ? new Error("offline") : detail()),
    "GET /rooms/demo/files": new Error("no files"),
    "GET /rooms/demo/permissions": new Error("no requests"),
  });
  fail = true;
  await room.reload("detail");
  const text = room.chat().textContent;
  const order = ["Could not load permission requests: no requests", "Could not refresh the room: offline",
    "Could not load files: no files"].map((message) => text.indexOf(message));
  assert.ok(order.every((at) => at >= 0), text);
  assert.deepEqual(order, order.toSorted((a, b) => a - b));
  assert.ok(room.header.querySelector(".room-head"));
});

test("a memory pause says when Strix starts turns again", async (t) => {
  const room = await renderRoom(t, {
    "GET /rooms/demo": detail({}, { memory_pause: { free_percent: 4, resume_percent: 10 } }),
  });
  const strip = room.chat().firstElementChild;
  assert.equal(strip.getAttribute("class"), "strip small");
  assert.equal(strip.getAttribute("role"), "status");
  assert.equal(strip.textContent.replace(/<!-- -->/g, ""),
    "Low memory (4% free): Strix is not starting new turns. Running turns continue and messages are kept; agents wake again at 10% free.");
});

test("the header names the project, the room and its worktree", async (t) => {
  let info = { folder: null, project: null };
  const room = await renderRoom(t, {
    "GET /rooms/demo": () => detail(info),
    "GET /rooms/demo/env": env({ git: { branch: "feat" } }),
  });
  const crumb = (selector) => room.header.querySelector(selector);
  const shown = () => [crumb(".crumb-folder").textContent, crumb(".crumb-folder").getAttribute("title"),
    crumb(".crumb-title").textContent, crumb(".crumb-title").getAttribute("title")];
  assert.deepEqual(shown(), ["No folder", "No folder", "Demo", "Demo"]);
  assert.equal(crumb(".crumb-worktree"), null);

  info = { folder: null, project: "strix", work_folder: "/repo/wt" };
  await room.reload("detail");
  assert.deepEqual(shown().slice(0, 2), ["strix", "strix"]);
  assert.equal(crumb(".crumb-worktree").getAttribute("class"), "crumb-worktree");
  assert.equal(crumb(".crumb-worktree").textContent, "Worktree");
  assert.equal(crumb(".crumb-worktree").getAttribute("title"), "feat\n/repo/wt");

  info = { work_folder: "/repo/wt", work_folder_missing: true };
  await room.reload("detail");
  assert.equal(crumb(".crumb-folder").getAttribute("title"), "/repo/strix");
  assert.equal(crumb(".crumb-worktree").getAttribute("class"), "crumb-worktree is-missing");
  assert.equal(crumb(".crumb-worktree").textContent, "Worktree not found");
});

test("the room info button names the branch and marks open pull requests", async (t) => {
  let state = env({ git: null });
  const room = await renderRoom(t, { "GET /rooms/demo": detail(), "GET /rooms/demo/env": () => state });
  const button = () => room.header.querySelector('[aria-label*="room info"]');
  const shown = () => [button().getAttribute("aria-label"), button().getAttribute("title"),
    button().querySelector(".dot-sm")?.getAttribute("style") ?? null];
  const show = async (next) => {
    state = next;
    await room.reload("env");
    return shown();
  };
  const both = (label, dot) => [label, label, dot];
  const red = "background:var(--err)";
  const yellow = "background:var(--warn)";
  assert.deepEqual(shown(), both("Open room info", null));
  assert.deepEqual(await show(env({ prs: [{ state: "merged", checks: "fail", conflict: true }] })),
    both("Open room info, main", null));
  assert.deepEqual(await show(env({ prs: [{ state: "open", checks: "pending" }] })), both("Open room info, main", yellow));
  assert.deepEqual(await show(env({ prs: [{ state: "draft", checks: "pending" }, { state: "open", checks: "fail" }] })),
    both("Open room info, main, a PR needs attention", red));
  assert.deepEqual(await show(env({ prs: [{ state: "open", checks: "pass", conflict: true }] })),
    both("Open room info, main, a PR needs attention", red));
  assert.deepEqual(await show(env({ prs: [{ state: "open", checks: "pass" }] })), both("Open room info, main", null));

  await room.click(button());
  assert.equal(button().getAttribute("aria-pressed"), "true");
  assert.equal(button().getAttribute("aria-label"), "Close room info, main");
  await room.click(button());
  assert.equal(button().getAttribute("aria-pressed"), "false");
  const canvas = () => room.header.querySelector('[aria-label$="canvas"]');
  assert.equal(canvas().getAttribute("title"), "Open canvas");
  await room.click(canvas());
  assert.deepEqual([canvas().getAttribute("title"), canvas().getAttribute("aria-pressed")], ["Close canvas", "true"]);
  await room.click(canvas());
  assert.equal(canvas().getAttribute("title"), "Open canvas");
});

test("Room info reads the project of the environment, else of the room", async (t) => {
  for (const [name, environment, expected] of [["room", env(), 3], ["environment", env({ project_id: 5 }), 5]]) {
    await t.test(name, async (sub) => {
      const room = await renderRoom(sub, {
        "GET /rooms/demo": detail({ project_id: 3 }),
        "GET /rooms/demo/env": environment,
      });
      await room.click(room.find("Open room info, main"));
      const rules = room.calls.filter((call) => call.includes("/permission-rules"));
      assert.equal(rules.at(-1), `GET /projects/${expected}/permission-rules`);
    });
  }
});

test("a narrow window gives the chat the space beside Room info", async (t) => {
  const room = await renderRoom(t, { "GET /rooms/demo": detail(), "GET /rooms/demo/env": env() }, { width: 800 });
  assert.equal(room.chat().getAttribute("class"), "room");
  assert.equal(room.chat().getAttribute("style") ?? "", "");
  await room.click(room.find("Open room info, main"));
  assert.equal(room.chat().getAttribute("class"), "room split");
  assert.match(room.chat().getAttribute("style"), /^flex:\s*1 1 0/);
  assert.equal(room.rootEl.querySelector(".splitter"), null);
});

test("sending, changing a task and deciding a request read the room again", async (t) => {
  const task = {
    id: 7, member_id: 1, provider: "claude", label: "Code", title: "Build", state: "queued", waiting_for: null,
    wait: null, can_request_review: false, note: null, run_seconds: 0, tool_count: 0, steps: [], tools: [],
  };
  const permission = {
    id: 9, member_id: 1, from: "Claude", provider: "claude", tool_name: "Bash", command: "cargo test",
    rule: "Bash(cargo test)", rules: [], dangerous: false, in_turn: false, once_only: false, script_trust: false,
    already_allowed: [], status: "pending", note: null, created_at: 500,
  };
  const room = await renderRoom(t, {
    "GET /rooms/demo": detail(),
    "GET /rooms/demo/tasks": [{ id: 1, message_id: null, created_at: 400, tasks: [task] }],
    "GET /rooms/demo/permissions": [permission],
    "POST /rooms/demo/messages": { id: 2 },
  }, { stored: new Map([["strix.draft.demo", "Hello"]]) });
  const reads = (requests) => ["", "/files", "/env", "/permissions"]
    .filter((suffix) => requests.includes(`GET /rooms/demo${suffix}`));

  // linkedom does not submit a form on a button click.
  const sent = await room.requests(() => act(async () => {
    room.document.querySelector(".composer form").dispatchEvent(new room.window.Event("submit", { bubbles: true, cancelable: true }));
  }));
  assert.ok(sent.includes("POST /rooms/demo/messages"), sent.join());
  assert.deepEqual(reads(sent), [""], "a message without files leaves the file list alone");

  await act(async () => {
    const row = room.document.querySelector('[data-task-id="7"]');
    row.open = true;
    row.dispatchEvent(new room.window.Event("toggle"));
  });
  const done = await room.requests(() => room.click(room.button("Mark done")));
  assert.deepEqual(reads(done), [""]);

  const decided = await room.requests(() => room.click(room.button("Deny")));
  assert.deepEqual(reads(decided), ["", "/env", "/permissions"]);
});

test("General room shows General breadcrumb, hides Canvas and Room info, closes saved panels, and keeps Full access", async (t) => {
  const stored = new Map([["strix.sidePanels.demo", JSON.stringify(["info", "canvas"])]]);
  const room = await renderRoom(t, {
    "GET /rooms/demo": detail(
      { folder: null, project: null, project_id: null, work_folder: null, general: true, permission_mode: "auto" },
      {
        full_access_eligible_member_ids: [1],
        members: [{
          id: 1, label: "Claude", app: "claude_code", status: "waiting", launched: true,
          model: null, effort: null, wake_error: null, writer: true, master: true, labels: [],
        }],
      },
    ),
    "GET /rooms/demo/messages?after=0": [
      { id: 1, from: "You", kind: "chat", created_at: 1, body: "See .strix/canvas/Flow/Login.html" },
    ],
    "GET /rooms/demo/env": env({ folder: null, project: null, project_id: null, git: null, prs: [] }),
  }, { stored });

  assert.equal(room.header.querySelector(".crumb-folder").textContent, "General");
  assert.equal(room.header.querySelector(".crumb-title").textContent, "Demo");
  assert.equal(room.header.querySelector(".crumb-worktree"), null);
  assert.equal(room.header.querySelector('[aria-label*="room info"]'), null);
  assert.equal(room.header.querySelector('[aria-label$="canvas"]'), null);
  assert.equal(room.rootEl.querySelector(".side-panel"), null);
  assert.equal(room.rootEl.querySelector(".canvas"), null);
  assert.equal(stored.has("strix.sidePanels.demo"), false);
  // Relative canvas paths are plain text, never canvas chips in General rooms.
  assert.equal(room.rootEl.querySelector("button.file-chip"), null);

  // Permission mode menu remains in the composer and offers Full access.
  const trigger = room.document.querySelector('.composer [aria-haspopup="menu"]');
  assert.equal(trigger.getAttribute("aria-label"), "Permission mode: Auto");
  await room.click(trigger);
  const options = Array.from(room.document.querySelectorAll('[role="menuitemradio"]'), (node) => node.textContent);
  assert.ok(options.some((label) => label.startsWith("Full access")), options.join("; "));
});

test("general_room_composer_accepts_uploads", async (t) => {
  class FileReaderStub {
    readAsDataURL() {
      queueMicrotask(() => {
        this.result = "data:text/plain;base64,aGk=";
        this.onload?.();
      });
    }
  }
  const previousReader = Object.getOwnPropertyDescriptor(globalThis, "FileReader");
  Object.defineProperty(globalThis, "FileReader", { configurable: true, writable: true, value: FileReaderStub });
  t.after(() => {
    if (previousReader) Object.defineProperty(globalThis, "FileReader", previousReader);
    else delete globalThis.FileReader;
  });

  const room = await renderRoom(t, {
    "GET /rooms/demo": detail({ folder: null, project: null, project_id: null, general: true }),
    "POST /rooms/demo/files": {
      id: 42, message_id: null, from: null, path: ".strix/files/note.txt", name: "note.txt",
      mime: "text/plain", bytes: 2, note: null, created_at: 1, sha256: "abc", linked: false,
    },
  });

  // "From project folder" and its hint are hidden in General rooms; "From this computer" stays.
  const attachMenuText = room.document.querySelector(".project-attach-options").textContent;
  assert.doesNotMatch(attachMenuText, /From project folder/);
  assert.doesNotMatch(attachMenuText, /Set a project folder/);
  assert.match(attachMenuText, /From this computer/);

  const fileInput = room.document.querySelector('input[type="file"]');
  const file = new room.window.File(["hi"], "note.txt", { type: "text/plain" });
  Object.defineProperty(fileInput, "files", { configurable: true, value: [file] });
  const requests = await room.requests(() => act(async () => {
    fileInput.dispatchEvent(new room.window.Event("change", { bubbles: true }));
  }));

  assert.ok(requests.includes("POST /rooms/demo/files"), requests.join());
  assert.equal(room.document.querySelector('[role="alert"]'), null);
});

test("General room can add an agent from the providers menu", async (t) => {
  const room = await renderRoom(t, {
    "GET /rooms/demo": detail({ code: "demo", folder: null, project: null, project_id: null, general: true }),
  });

  await room.click(room.header.querySelector(".header-providers button"));
  const add = room.button("Add Claude");
  assert.equal(add.disabled, false);
  assert.doesNotMatch(room.header.querySelector("#providers-menu").textContent, /no project folder/);
  const requests = await room.requests(() => room.click(add));
  assert.ok(requests.some((request) => request.startsWith("POST ")), requests.join());
});
