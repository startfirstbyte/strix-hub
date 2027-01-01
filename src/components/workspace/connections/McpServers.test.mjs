// The MCP servers section of Connections against a stand-in Hub (acceptance criteria of issue #22).
import assert from "node:assert/strict";
import { after, before, test } from "node:test";
import { notifyManager, QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { parseHTML } from "linkedom";
import { act, createElement } from "react";
import { createServer } from "vite";

const { window, document } = parseHTML("<html><body><div id='root'></div></body></html>");
document.oninput = null;
// linkedom does not track focus.
let focused = null;
window.HTMLElement.prototype.focus = function focus() {
  // eslint-disable-next-line @typescript-eslint/no-this-alias -- record which element was focused
  focused = this;
};
Object.defineProperty(document, "activeElement", { configurable: true, get: () => focused ?? document.body });

const stored = new Map();
const globals = {
  window, document, IS_REACT_ACT_ENVIRONMENT: true,
  localStorage: {
    getItem: (key) => stored.get(key) ?? null,
    setItem: (key, value) => { stored.set(key, value); },
    removeItem: (key) => { stored.delete(key); },
  },
};
const previous = new Map();
let server, McpServers, hub, createRoot;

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
  ({ default: McpServers } = await server.ssrLoadModule("/src/components/workspace/connections/McpServers.tsx"));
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

const root = () => document.getElementById("root");
const text = () => root().textContent;
const all = (selector) => Array.from(root().querySelectorAll(selector));
/** A control by accessible name: its aria-label, else its text. */
const control = (name) =>
  all("button, input, select, textarea").find(
    (item) => (item.getAttribute("aria-label") ?? item.textContent.trim()) === name,
  );
const field = (label) =>
  all("label").find((item) => item.textContent.startsWith(label))?.querySelector("input, textarea, select");
const alerts = () => all("[role=alert]").map((item) => item.textContent).join(" | ");
const statuses = () => all("[role=status]").map((item) => item.textContent).join(" | ");

const fire = (element, type) =>
  act(async () => element.dispatchEvent(new window.Event(type, { bubbles: true, cancelable: true })));
const click = (element) => fire(element, "click");
const submit = () => fire(root().querySelector("form"), "submit");

/** The button that opens a server row, found by the server's name. */
const toggle = (name) => control(name);
const openRow = (name) => click(toggle(name));
const moreActions = (name) => click(control(`More actions for ${name}`));
const details = (name) => document.getElementById(toggle(name).getAttribute("aria-controls"));
const hidden = (element) => Boolean(element.closest("[hidden]"));

function type(element, value) {
  if (element.tagName === "INPUT") element.type = element.getAttribute("type") || "text";
  Object.getOwnPropertyDescriptor(Object.getPrototypeOf(element), "value").set.call(element, value);
  return fire(element, "input");
}

function tick(box, checked) {
  box.type = "checkbox";
  box.checked = checked;
  return click(box);
}

const projectRoom = (code, id, name) => ({
  code, project_id: id, project: name, folder: `/work/${name}`, folder_missing: false,
});

const row = (over = {}) => ({
  id: 1, name: "codegraph", trust: "trusted", command: "codegraph", args: ["serve", "--mcp"],
  env_names: [], shared: false, enabled: true, revision: 2, policies: {}, tools: null,
  tool_fingerprints: {}, digest: "digest-1", status: [], ...over,
});

const explore = {
  name: "codegraph_explore", description: "Read <b>source</b> for a symbol.", annotations: { readOnlyHint: true },
};
const withTools = (over = {}) =>
  row({ tools: [explore], tool_fingerprints: { codegraph_explore: "f1" }, ...over });

/** Mount the section over `state.servers`; a test changes that list as the Hub would. */
async function mount(t, { servers = [], proposals = [], rooms = [projectRoom("a", 7, "strix")] } = {}) {
  const state = { servers, proposals, rooms, reads: 0 };
  t.mock.method(hub, "mcpServerProposals", async () => structuredClone(state.proposals));
  t.mock.method(hub, "mcpServers", async () => {
    state.reads += 1;
    return structuredClone(state.servers);
  });
  t.mock.method(hub, "rooms", async () => state.rooms);
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  const mounted = createRoot(root());
  t.after(async () => {
    await act(async () => mounted.unmount());
    client.clear();
    stored.clear();
    focused = null;
  });
  await act(async () =>
    mounted.render(createElement(QueryClientProvider, { client }, createElement(McpServers))),
  );
  return state;
}

test("with no servers the section explains MCP servers and offers Add server", async (t) => {
  await mount(t);
  assert.match(text(), /local programs that give agents extra tools/);
  assert.match(text(), /No MCP servers yet/);
  assert.ok(control("Add server"));
});

test("a pending or failed read is not shown as an empty list", async (t) => {
  let release;
  const reads = t.mock.method(hub, "mcpServers", () => new Promise((_, reject) => { release = reject; }));
  t.mock.method(hub, "rooms", async () => []);
  t.mock.method(hub, "mcpServerProposals", async () => []);
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  const mounted = createRoot(root());
  t.after(async () => { await act(async () => mounted.unmount()); client.clear(); });
  await act(async () => mounted.render(createElement(QueryClientProvider, { client }, createElement(McpServers))));
  assert.match(statuses(), /Loading MCP servers/);
  assert.doesNotMatch(text(), /No MCP servers yet/);

  await act(async () => release("Hub offline"));

  assert.match(alerts(), /Could not load MCP servers: Hub offline/);
  assert.doesNotMatch(text(), /No MCP servers yet|Loading MCP servers/);
  assert.equal(control("Add server"), undefined);

  reads.mock.mockImplementation(async () => []);
  await click(control("Retry"));

  assert.doesNotMatch(text(), /Hub offline/);
  assert.match(text(), /No MCP servers yet/);
});

test("add codegraph, review the command, enable it, and see it connected with its tools", async (t) => {
  const state = await mount(t);
  const created = t.mock.method(hub, "createMcpServer", async () => {
    state.servers = [row({ enabled: false })];
    return {};
  });
  const enabled = t.mock.method(hub, "setMcpServerEnabled", async () => {
    state.servers = [row()];
    return {};
  });
  const tested = t.mock.method(hub, "testMcpServer", async () => {
    state.servers = [withTools()];
    return { id: 1 };
  });

  await click(control("Add server"));
  assert.equal(focused, field("Name"), "focus moves into the form");
  await type(field("Name"), "codegraph");
  await type(field("Command"), "codegraph");
  await type(field("Arguments"), "serve\n\n--mcp");

  assert.deepEqual(all("ol[aria-label=Arguments] li").map((item) => item.textContent), ["serve", "--mcp"]);
  assert.match(text(), /runs with your access, outside the provider sandbox/);

  await submit();

  assert.deepEqual(created.mock.calls[0].arguments[0], {
    name: "codegraph", command: "codegraph", args: ["serve", "--mcp"], shared: false, env: {},
  });
  assert.equal(root().querySelector("form"), null);
  assert.equal(focused, control("Add server"), "focus returns to the trigger");
  assert.match(text(), /Off/);
  assert.equal(control("Test codegraph").disabled, true);
  assert.match(text(), /Enable the server to test it/);
  assert.equal(control("Enabled: codegraph").getAttribute("aria-checked"), "false");
  assert.equal(toggle("codegraph").getAttribute("aria-expanded"), "false");

  await click(control("Enabled: codegraph"));

  assert.deepEqual(enabled.mock.calls[0].arguments, [1, true]);
  assert.deepEqual(tested.mock.calls[0].arguments, [1, 7], "enabling runs Test in the project");
  assert.equal(control("Enabled: codegraph").getAttribute("aria-checked"), "true");
  assert.match(statuses(), /Test connected in strix: 1 tool listed\./);
  assert.equal(toggle("codegraph").getAttribute("aria-expanded"), "true", "a successful test opens the row");
  assert.equal(hidden(details("codegraph")), false);
  assert.match(text(), /codegraph_explore/);
  assert.equal(root().querySelector(".mcp-description b"), null, "server text stays plain text");
  assert.match(root().querySelector(".mcp-description").textContent, /<b>source<\/b>/);
});

test("a command that cannot start shows the error on the row, and the user can edit and retry", async (t) => {
  const state = await mount(t, { servers: [row({ command: "codegrap" })] });
  let fail = true;
  const tested = t.mock.method(hub, "testMcpServer", async () => {
    if (fail) throw "MCP server failed to start";
    state.servers = [withTools({ revision: 3 })];
    return { id: 1 };
  });
  t.mock.method(hub, "updateMcpServer", async () => {
    state.servers = [row({ revision: 3 })];
    return {};
  });

  await click(control("Test codegraph"));
  assert.match(alerts(), /Could not test: MCP server failed to start/);
  assert.doesNotMatch(statuses(), /Connected/);
  assert.equal(toggle("codegraph").getAttribute("aria-expanded"), "false", "a failed test opens nothing");

  await moreActions("codegraph");
  await click(control("Edit codegraph"));
  assert.equal(control("More actions for codegraph").disabled, true, "Edit cannot be hidden while its form is open");
  assert.match(text(), /resets tool permissions/);
  await type(field("Command"), "codegraph");
  await submit();
  assert.equal(focused, control("Edit codegraph"));

  fail = false;
  await click(control("Test codegraph"));

  assert.equal(tested.mock.callCount(), 2);
  assert.doesNotMatch(alerts(), /Could not test/);
  assert.match(statuses(), /1 tool listed/);
});

test("a failed live process shows its last error and folder", async (t) => {
  await mount(t, {
    servers: [row({ status: [{ folder: "/work/strix", state: "failed", last_error: "MCP server exited" }] })],
  });
  assert.match(text(), /Failed in \/work\/strix: MCP server exited/);
  assert.equal(toggle("codegraph").getAttribute("aria-expanded"), "false");
  const line = all("span").find((item) => item.textContent.startsWith("Failed in /work/strix"));
  assert.equal(hidden(line), false, "a collapsed row keeps the failure on screen");
});

const failedIn = (...folders) =>
  row({ status: folders.map((folder) => ({ folder, state: "failed", last_error: "MCP server exited" })) });

test("a failed process offers its own error output, read only once it is opened", async (t) => {
  await mount(t, { servers: [failedIn("/work/strix", "/work/docs")] });
  const read = t.mock.method(hub, "mcpServerErrorOutput", async () => [
    { folder: "/work/docs", output: "docs failed" },
    { folder: "/work/strix", output: "env: <b>node</b>: No such file" },
  ]);
  assert.equal(read.mock.callCount(), 0);

  const button = control("Error output of codegraph in /work/strix");
  await click(button);
  assert.deepEqual(read.mock.calls[0].arguments, [1]);
  assert.equal(button.getAttribute("aria-expanded"), "true");
  assert.deepEqual(all("pre").map((item) => item.textContent), ["env: <b>node</b>: No such file"]);
  assert.equal(root().querySelector("pre b"), null, "server text stays plain text");

  await openRow("codegraph");
  assert.equal(all("pre").length, 1, "opening the row keeps the output open");
  await click(control("Error output of codegraph in /work/strix"));
  assert.equal(all("pre").length, 0);
});

test("missing, outdated and refused error output are told apart", async (t) => {
  await mount(t, { servers: [failedIn("/work/strix")] });
  let answer = async () => [{ folder: "/work/strix", output: null }];
  t.mock.method(hub, "mcpServerErrorOutput", () => answer());
  const button = () => control("Error output of codegraph in /work/strix");
  const reopen = async () => {
    await click(button());
    await click(button());
  };
  await click(button());
  assert.match(text(), /The server wrote no error output/);

  answer = async () => [];
  await reopen();
  assert.match(text(), /no longer failed/);

  answer = async () => { throw "Only the Strix desktop app can change or test MCP servers."; };
  await reopen();
  assert.match(alerts(), /Could not load the error output: Only the Strix desktop app/);
});

test("a second failed test replaces the error output that is still open", async (t) => {
  await mount(t, { servers: [failedIn("/work/strix")] });
  let output = "first failure";
  t.mock.method(hub, "mcpServerErrorOutput", async () => [{ folder: "/work/strix", output }]);
  t.mock.method(hub, "testMcpServer", async () => {
    output = "second failure";
    throw "MCP server exited";
  });
  await click(control("Error output of codegraph in /work/strix"));
  assert.equal(all("pre")[0].textContent, "first failure");
  await click(control("Test codegraph"));
  assert.equal(all("pre")[0].textContent, "second failure");
});

test("a failed save keeps the form and its input, and a second submit is ignored while saving", async (t) => {
  await mount(t);
  let refuse;
  const created = t.mock.method(hub, "createMcpServer", () => new Promise((_, reject) => { refuse = reject; }));
  await click(control("Add server"));
  await type(field("Name"), "blender");
  await type(field("Command"), "uvx");

  await submit();
  await submit();
  assert.equal(created.mock.callCount(), 1);
  assert.equal(control("Saving…").disabled, true);
  assert.equal(control("Cancel").disabled, true);
  await act(async () => refuse("MCP credential store unavailable"));

  assert.match(alerts(), /Could not save: MCP credential store unavailable/);
  assert.equal(field("Name").value, "blender");
  assert.equal(field("Command").value, "uvx");

  await click(control("Cancel"));
  assert.equal(root().querySelector("form"), null);
  assert.equal(focused, control("Add server"));
});

test("an invalid form is not sent and names each problem", async (t) => {
  await mount(t);
  const created = t.mock.method(hub, "createMcpServer", async () => ({}));
  await click(control("Add server"));
  await type(field("Name"), "strix");
  await submit();

  assert.equal(created.mock.callCount(), 0);
  assert.match(alerts(), /The name strix is taken/);
  assert.match(alerts(), /Enter a command/);
  assert.equal(field("Name").getAttribute("aria-invalid"), "true");
});

test("editing shows a saved secret as Saved without its value and keeps or replaces it", async (t) => {
  await mount(t, { servers: [row({ env_names: ["API_KEY", "TOKEN"], enabled: false })] });
  const updated = t.mock.method(hub, "updateMcpServer", async () => ({}));

  await moreActions("codegraph");
  await click(control("Edit codegraph"));
  const key = control("Value of API_KEY");
  assert.equal(key.getAttribute("type"), "password");
  assert.equal(key.value, "");
  assert.equal(key.getAttribute("placeholder"), "Saved");
  assert.equal(document.getElementById(key.getAttribute("aria-describedby")).textContent,
    "Saved. Leave blank to keep it.");
  await type(control("Value of TOKEN"), "new-secret");
  assert.doesNotMatch(text(), /new-secret/);
  await submit();

  assert.deepEqual(updated.mock.calls[0].arguments[1].env, { API_KEY: null, TOKEN: "new-secret" });
});

test("changing a tool from Ask to Allow sends the revision and fingerprint and shows the new rule", async (t) => {
  const state = await mount(t, { servers: [withTools()] });
  let finish;
  const saved = t.mock.method(hub, "setMcpToolPolicy", () => new Promise((resolve) => { finish = resolve; }));
  const allow = () => control("Allow codegraph_explore on codegraph");
  const ask = () => control("Ask codegraph_explore on codegraph");
  const readOnly = () => control("Read-only: codegraph_explore on codegraph");
  await openRow("codegraph");
  assert.equal(ask().getAttribute("aria-pressed"), "true");
  assert.equal(readOnly().checked, false, "the server's hint is never preselected");
  assert.match(text(), /says this tool only reads/);

  await click(allow());
  assert.equal(allow().disabled, true);
  assert.equal(readOnly().disabled, true);
  state.servers = [withTools({ policies: { codegraph_explore: { policy: "allow", read_only: false, fingerprint: "f1" } } })];
  await act(async () => finish({}));

  assert.deepEqual(saved.mock.calls[0].arguments, [1, {
    revision: 2, tool: "codegraph_explore", fingerprint: "f1", policy: "allow", read_only: false,
  }]);
  assert.equal(allow().getAttribute("aria-pressed"), "true");
  assert.equal(ask().getAttribute("aria-pressed"), "false");
  assert.equal(allow().disabled, false);

  await tick(readOnly(), true);
  assert.equal(saved.mock.calls[1].arguments[1].read_only, true);
  assert.equal(saved.mock.calls[1].arguments[1].policy, "allow");
  await act(async () => finish({}));
});

test("a refused tool choice shows the error and reads the list again", async (t) => {
  const state = await mount(t, { servers: [withTools()] });
  t.mock.method(hub, "setMcpToolPolicy", async () => { throw "MCP server changed. Reload and try again."; });
  const reads = state.reads;
  await openRow("codegraph");

  await click(control("Block codegraph_explore on codegraph"));

  assert.match(alerts(), /Could not save the tool rule: MCP server changed/);
  assert.equal(state.reads, reads + 1);
  await click(control("Dismiss"));
  assert.doesNotMatch(alerts(), /Could not save/);
});

test("a changed definition shows Ask with a note, and Block stays", async (t) => {
  const changed = withTools({
    tools: [explore, { name: "delete" }],
    tool_fingerprints: { codegraph_explore: "f2", delete: "d2" },
    policies: {
      codegraph_explore: { policy: "allow", read_only: true, fingerprint: "f1" },
      delete: { policy: "block", read_only: false, fingerprint: "d1" },
    },
  });
  await mount(t, { servers: [changed] });
  await openRow("codegraph");

  assert.equal(control("Ask codegraph_explore on codegraph").getAttribute("aria-pressed"), "true");
  assert.equal(control("Read-only: codegraph_explore on codegraph").checked, false);
  assert.equal(control("Block delete on codegraph").getAttribute("aria-pressed"), "true");
  assert.equal(all("table .chip").length, 1);
  assert.match(text(), /Definition changed/);
});

test("remove asks first with focus on Cancel, then removes the server and its secrets", async (t) => {
  const state = await mount(t, { servers: [row()] });
  const removed = t.mock.method(hub, "deleteMcpServer", async () => {
    state.servers = [];
    return {};
  });

  await moreActions("codegraph");
  await click(control("Remove codegraph"));
  assert.match(text(), /stops the server and deletes its saved secrets/);
  assert.equal(focused, control("Cancel"));
  await click(control("Cancel"));
  assert.equal(removed.mock.callCount(), 0);
  assert.equal(focused, control("Remove codegraph"));

  await click(control("Remove codegraph"));
  await click(control("Remove server codegraph"));

  assert.deepEqual(removed.mock.calls[0].arguments, [1]);
  assert.match(text(), /No MCP servers yet/);
  assert.equal(focused, control("Add server"));
});

test("a server that needs confirmation shows what Confirm approves and sends its digest", async (t) => {
  const state = await mount(t, {
    servers: [row({
      trust: "needs_confirmation", env_names: ["API_KEY"],
      policies: { codegraph_explore: { policy: "allow", read_only: true, fingerprint: "f1" } },
    })],
  });
  const confirmed = t.mock.method(hub, "confirmMcpServer", async () => {
    state.servers = [row()];
    return {};
  });
  assert.match(text(), /Needs confirmation/);
  assert.match(text(), /API_KEY/);
  assert.match(text(), /codegraph_explore: allow, read-only/);
  assert.equal(control("Test codegraph"), undefined);

  await click(control("Confirm codegraph"));

  assert.deepEqual(confirmed.mock.calls[0].arguments, [1, "digest-1"]);
  assert.ok(control("Test codegraph"));
});

test("an invalid row offers only Remove", async (t) => {
  await mount(t, { servers: [{ id: 4, name: null, trust: "invalid", status: [] }] });
  assert.match(text(), /Server #4/);
  assert.match(text(), /Invalid/);
  assert.deepEqual(all("li button").map((item) => item.getAttribute("aria-label")), ["Remove Server #4"]);
});

test("a locked credential store leaves only Remove and read-only tool rules", async (t) => {
  await mount(t, { servers: [withTools({ trust: "credential_store_unavailable" })] });
  assert.match(text(), /Credential store unavailable/);
  assert.equal(control("Test codegraph"), undefined);
  await openRow("codegraph");
  assert.equal(control("Allow codegraph_explore on codegraph").disabled, true);
  await moreActions("codegraph");
  assert.ok(control("Remove codegraph"));
  assert.equal(control("Edit codegraph"), undefined);
});

test("Test uses the last viewed room's project, and the user can pick another", async (t) => {
  stored.set("strix.lastRoom", "b");
  await mount(t, { servers: [row()], rooms: [projectRoom("a", 7, "strix"), projectRoom("b", 8, "site")] });
  const tested = t.mock.method(hub, "testMcpServer", async () => ({ id: 1 }));

  await click(control("Test codegraph"));
  assert.deepEqual(tested.mock.calls[0].arguments, [1, 8]);

  const select = field("Test in");
  // linkedom clears the other options itself, also when `selected` is set to false.
  select.querySelector("option[value='7']").selected = true;
  await fire(select, "change");
  await click(control("Test codegraph"));
  assert.deepEqual(tested.mock.calls[1].arguments, [1, 7]);
});

test("without a project Test is disabled with a hint, and enabling does not test", async (t) => {
  const state = await mount(t, { servers: [row({ enabled: false })], rooms: [] });
  t.mock.method(hub, "setMcpServerEnabled", async () => { state.servers = [row()]; return {}; });
  const tested = t.mock.method(hub, "testMcpServer", async () => ({ id: 1 }));

  await click(control("Enabled: codegraph"));

  const button = control("Test codegraph");
  assert.equal(button.disabled, true);
  assert.equal(document.getElementById(button.getAttribute("aria-describedby")).textContent,
    "Test needs a project. Open a room in a project folder first.");
  assert.equal(tested.mock.callCount(), 0);
});

test("results stay with their server and a running test cannot be started twice", async (t) => {
  await mount(t, { servers: [row(), row({ id: 2, name: "blender" })] });
  let fail;
  const tested = t.mock.method(hub, "testMcpServer", () => new Promise((_, reject) => { fail = reject; }));

  await click(control("Test codegraph"));
  await click(control("Test codegraph"));
  assert.equal(tested.mock.callCount(), 1);
  assert.equal(control("Test blender").disabled, false);
  await act(async () => fail("MCP server failed to start"));

  const [first, second] = all("li.mcp-server");
  assert.match(first.textContent, /Could not test/);
  assert.doesNotMatch(second.textContent, /Could not test/);
});

test("every control is a native control with an accessible name", async (t) => {
  await mount(t, { servers: [withTools({ env_names: ["API_KEY"] })] });
  await openRow("codegraph");
  await moreActions("codegraph");
  await click(control("Edit codegraph"));
  await click(control("Remove codegraph"));

  for (const item of all("button, input, select, textarea")) {
    const name = item.getAttribute("aria-label") ?? item.closest("label")?.textContent ?? item.textContent;
    assert.ok(name.trim(), item.outerHTML);
    assert.ok(!(Number(item.getAttribute("tabindex")) < 0), item.outerHTML);
  }
  assert.equal(all("[tabindex], [role=button], div[onclick]").length, 0);
});

test("rows start collapsed, and each opens its own command and tools", async (t) => {
  await mount(t, { servers: [withTools(), row({ id: 2, name: "blender" })] });

  for (const name of ["codegraph", "blender"]) {
    assert.equal(toggle(name).getAttribute("aria-expanded"), "false");
    assert.equal(hidden(details(name)), true);
    assert.equal(control(`Edit ${name}`), undefined);
    assert.equal(control(`Remove ${name}`), undefined);
  }

  await openRow("codegraph");

  assert.equal(toggle("codegraph").getAttribute("aria-expanded"), "true");
  assert.equal(hidden(details("codegraph")), false);
  assert.equal(details("codegraph").querySelector("code").getAttribute("title"), "codegraph serve --mcp");
  assert.equal(hidden(details("blender")), true);

  await openRow("codegraph");
  assert.equal(hidden(details("codegraph")), true);
});

test("a tool description opens from the tool's name", async (t) => {
  await mount(t, { servers: [withTools()] });
  await openRow("codegraph");
  const name = control("codegraph_explore");
  assert.equal(name.getAttribute("aria-expanded"), "false");

  await click(name);

  assert.equal(name.getAttribute("aria-expanded"), "true");
  assert.match(document.getElementById(name.getAttribute("aria-controls")).className, /is-open/);
});

test("a server that needs confirmation shows its settings without opening anything", async (t) => {
  await mount(t, { servers: [row({ trust: "needs_confirmation" })] });

  assert.equal(toggle("codegraph").getAttribute("aria-expanded"), "false");
  assert.equal(hidden(root().querySelector(".mcp-review")), false);
  assert.equal(hidden(control("Confirm codegraph")), false);
});

test("a collapsed row counts its tools, read-only marks and changed definitions", async (t) => {
  await mount(t, {
    servers: [
      withTools({
        tools: [explore, { name: "status" }, { name: "delete" }],
        tool_fingerprints: { codegraph_explore: "f1", status: "s1", delete: "d2" },
        policies: {
          codegraph_explore: { policy: "allow", read_only: true, fingerprint: "f1" },
          status: { policy: "allow", read_only: true, fingerprint: "s1" },
          delete: { policy: "allow", read_only: false, fingerprint: "d1" },
        },
      }),
      row({ id: 2, name: "blender" }),
    ],
  });

  const [first, second] = all("li.mcp-server");
  assert.equal(first.querySelector(".mcp-totals").textContent, "3 tools · 2 read-only");
  assert.equal(first.querySelector(".mcp-head .chip").textContent, "1 tool changed");
  assert.equal(second.querySelector(".mcp-totals").textContent, "No tool list yet");
  assert.equal(second.querySelector(".chip"), null);
});

async function previewJson(value) {
  await click(control("Import JSON"));
  await type(field("Paste mcpServers JSON"), typeof value === "string" ? value : JSON.stringify({ mcpServers: value }));
  await click(control("Preview"));
}

test("preview keeps invalid input and returns focus on cancel", async (t) => {
  await mount(t);
  await previewJson("{bad");
  assert.match(alerts(), /Invalid JSON/);
  assert.equal(field("Paste mcpServers JSON").value, "{bad");
  await click(control("Cancel import"));
  assert.equal(document.activeElement, control("Import JSON"));
});

test("preview shows launch details, skips URLs and imports only selected local servers on confirmation", async (t) => {
  await mount(t);
  const create = t.mock.method(hub, "createMcpServer", async () => {});
  const local = { command: "codegraph", args: ["serve", "--mcp"], env: { TOKEN: "hidden-secret" } };
  await previewJson({ codegraph: { ...local, autoApprove: true, unknown: 5 }, other: local, remote: { url: "https://example.org" } });
  const preview = root().querySelector(".mcp-list").textContent;
  assert.match(preview, /codegraph serve --mcp/);
  assert.match(preview, /TOKEN/);
  assert.doesNotMatch(preview, /hidden-secret/);
  assert.match(preview, /autoApprove, unknown/);
  assert.match(preview, /Remote\/URL/);
  assert.match(text(), /start at Ask/);
  await tick(control("Import other"), false);
  assert.equal(create.mock.callCount(), 0);
  await click(control("Import selected"));
  assert.deepEqual(create.mock.calls.map((call) => call.arguments[0]), [{ ...local, name: "codegraph", shared: false }]);
});

test("existing name defaults to skip and requires explicit rename or replace", async (t) => {
  await mount(t, { servers: [row()] });
  const create = t.mock.method(hub, "createMcpServer", async () => {});
  const update = t.mock.method(hub, "updateMcpServer", async () => {});
  const block = { codegraph: { command: "new" } };
  await previewJson(block);
  assert.ok(control("Import selected").disabled);
  await type(control("Rename codegraph"), "copy");
  await click(control("Import selected"));
  assert.equal(create.mock.calls[0].arguments[0].name, "copy");
  assert.equal(update.mock.callCount(), 0);
  await previewJson(block);
  await click(control("Replace codegraph with codegraph"));
  await click(control("Import selected"));
  assert.equal(update.mock.calls[0].arguments[0], 1);
});

test("retry after partial failure never resubmits the successful server", async (t) => {
  await mount(t);
  const names = [];
  t.mock.method(hub, "createMcpServer", async ({ name }) => {
    names.push(name);
    if (names.length === 2) throw new Error("Credential store unavailable");
  });
  await previewJson({ a: { command: "a" }, b: { command: "b", env: { TOKEN: "secret" } } });
  await click(control("Import selected"));
  assert.match(statuses(), /Imported: a/);
  assert.match(alerts(), /Credential store unavailable/);
  assert.doesNotMatch(alerts(), /secret/);
  await click(control("Import selected"));
  assert.deepEqual(names, ["a", "b", "b"]);
});

const suggestion = (over = {}) => ({
  id: 3, name: "playwright", command: "npx", args: ["-y", "@playwright/mcp@latest", "--title", "two words"],
  env_names: ["API_TOKEN", "constructor"], shared: false, reason: "To check the UI in a real browser.",
  proposed_by: "Claude", created_at: 1, ...over,
});
const review = () => control("Review playwright");
const approve = () => control("Add server playwright");
const value = (name) => control(`Value of ${name} for playwright`);
const card = () => root().querySelector("li.mcp-proposal");

async function fillValues() {
  await type(value("API_TOKEN"), "private-token");
  await type(value("constructor"), "second");
}

test("a suggestion shows who sent it and exactly what Add server would run, with no servers too", async (t) => {
  await mount(t, { proposals: [suggestion()] });

  assert.match(card().textContent, /Claude suggests/);
  assert.equal(card().querySelector(".mcp-proposal-command").textContent,
    'npx -y @playwright/mcp@latest --title "two words"');
  assert.equal(review().getAttribute("aria-expanded"), "false");
  const body = document.getElementById(review().getAttribute("aria-controls"));
  assert.equal(hidden(body), true);
  assert.match(text(), /No MCP servers yet/);

  await click(review());

  assert.equal(review().getAttribute("aria-expanded"), "true");
  assert.equal(hidden(body), false);
  assert.match(body.querySelector("blockquote").textContent, /To check the UI in a real browser\./);
  assert.equal(body.querySelector("dd code").textContent, "npx");
  assert.deepEqual(Array.from(body.querySelectorAll("ol[aria-label=Arguments] li")).map((item) => item.textContent),
    ["-y", "@playwright/mcp@latest", "--title", "two words"]);
  assert.match(body.textContent, /one per project/);
  assert.match(body.textContent, /runs with your access, outside the provider sandbox/);
  assert.match(body.textContent, /Added off\. Every tool starts at Ask\./);
  assert.equal(value("API_TOKEN").getAttribute("type"), "password");
  assert.equal(value("API_TOKEN").getAttribute("placeholder"), "You type the value");
  assert.equal(approve().disabled, true);
  await type(value("API_TOKEN"), "private-token");
  assert.equal(approve().disabled, true, "every variable needs a value");
});

test("adding a suggestion sends the shown draft and the typed values, then dismisses it", async (t) => {
  const state = await mount(t, { proposals: [suggestion({ shared: true })] });
  const calls = [];
  let finish;
  const created = t.mock.method(hub, "createMcpServer", () => new Promise((resolve) => {
    calls.push("create");
    finish = resolve;
  }));
  const dismissed = t.mock.method(hub, "dismissMcpServerProposal", async () => {
    calls.push("dismiss");
    state.proposals = [];
    return {};
  });
  await click(review());
  assert.match(card().textContent, /one shared copy/);
  await fillValues();

  await click(approve());
  await submit();
  assert.equal(approve().disabled, true);
  assert.equal(control("Dismiss playwright").disabled, true);
  state.servers = [row({ name: "playwright", enabled: false })];
  await act(async () => finish({}));

  assert.equal(created.mock.callCount(), 1);
  assert.deepEqual(created.mock.calls[0].arguments[0], {
    name: "playwright", command: "npx", args: ["-y", "@playwright/mcp@latest", "--title", "two words"],
    shared: true, env: { API_TOKEN: "private-token", constructor: "second" },
  });
  assert.deepEqual(calls, ["create", "dismiss"]);
  assert.deepEqual(dismissed.mock.calls[0].arguments, [3]);
  assert.equal(card(), null);
  assert.equal(control("Enabled: playwright").getAttribute("aria-checked"), "false");
  assert.equal(focused, control("Add server"));
});

test("a failed add shows the error, keeps the typed values and dismisses nothing", async (t) => {
  await mount(t, { proposals: [suggestion()] });
  t.mock.method(hub, "createMcpServer", async () => { throw "MCP credential store unavailable"; });
  const dismissed = t.mock.method(hub, "dismissMcpServerProposal", async () => ({}));
  await click(review());
  await fillValues();

  await submit();

  assert.match(alerts(), /Could not add the server: MCP credential store unavailable/);
  assert.equal(value("API_TOKEN").value, "private-token");
  assert.equal(value("constructor").value, "second");
  assert.equal(approve().disabled, false);
  assert.equal(dismissed.mock.callCount(), 0);
});

test("an added server whose suggestion stays cannot be added a second time", async (t) => {
  const state = await mount(t, { proposals: [suggestion({ env_names: [] })] });
  const created = t.mock.method(hub, "createMcpServer", async () => ({}));
  let fail = true;
  t.mock.method(hub, "dismissMcpServerProposal", async () => {
    if (fail) throw "Hub offline";
    state.proposals = [];
    return {};
  });
  await click(review());

  await submit();

  assert.match(alerts(), /The server was added, but this suggestion could not be dismissed: Hub offline/);
  assert.match(statuses(), /playwright was added/);
  assert.equal(approve().disabled, true);
  await submit();
  assert.equal(created.mock.callCount(), 1);

  fail = false;
  await click(control("Dismiss playwright"));
  assert.equal(card(), null);
});

test("Dismiss removes a suggestion without adding a server", async (t) => {
  const state = await mount(t, { proposals: [suggestion()] });
  const created = t.mock.method(hub, "createMcpServer", async () => ({}));
  const dismissed = t.mock.method(hub, "dismissMcpServerProposal", async () => {
    state.proposals = [];
    return {};
  });

  await click(control("Dismiss playwright"));

  assert.deepEqual(dismissed.mock.calls[0].arguments, [3]);
  assert.equal(created.mock.callCount(), 0);
  assert.equal(card(), null);
  assert.equal(focused, control("Add server"));
});

test("a failed read of suggestions is named and can be retried", async (t) => {
  t.mock.method(hub, "mcpServers", async () => []);
  t.mock.method(hub, "rooms", async () => []);
  const reads = t.mock.method(hub, "mcpServerProposals", async () => { throw "Hub offline"; });
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  const mounted = createRoot(root());
  t.after(async () => { await act(async () => mounted.unmount()); client.clear(); });
  await act(async () => mounted.render(createElement(QueryClientProvider, { client }, createElement(McpServers))));
  assert.match(alerts(), /Could not load MCP server suggestions: Hub offline/);

  reads.mock.mockImplementation(async () => [suggestion()]);
  await click(control("Retry loading suggestions"));

  assert.doesNotMatch(alerts(), /Hub offline/);
  assert.match(card().textContent, /Claude suggests/);
});

test("a running action says Working, and each failed one is named", async (t) => {
  const state = await mount(t, { servers: [row()] });
  let refuse;
  t.mock.method(hub, "setMcpServerEnabled", () => new Promise((_, reject) => { refuse = reject; }));
  const tested = t.mock.method(hub, "testMcpServer", async () => ({ id: 1 }));
  t.mock.method(hub, "deleteMcpServer", async () => { throw "locked"; });

  await click(control("Enabled: codegraph"));
  assert.match(statuses(), /Working…/);
  const reads = state.reads;
  await act(async () => refuse("no key"));
  assert.match(alerts(), /Could not disable: no key/);
  assert.doesNotMatch(statuses(), /Working/);
  assert.equal(state.reads, reads + 1, "a failed write reads the list again");

  state.servers = [row({ enabled: false })];
  await click(control("Enabled: codegraph"));
  await act(async () => refuse("no key"));
  await click(control("Enabled: codegraph"));
  await act(async () => refuse("no key"));
  assert.match(alerts(), /Could not enable: no key/);
  assert.equal(tested.mock.callCount(), 0, "a server that was not enabled is not tested");

  await moreActions("codegraph");
  await click(control("Remove codegraph"));
  await click(control("Remove server codegraph"));
  assert.match(alerts(), /Could not remove: locked/);
});

test("a failed Confirm is named", async (t) => {
  await mount(t, { servers: [row({ trust: "needs_confirmation" })] });
  t.mock.method(hub, "confirmMcpServer", async () => { throw "changed"; });

  await click(control("Confirm codegraph"));

  assert.match(alerts(), /Could not confirm: changed/);
});

test("a test result is dropped by a switch or a save, and shown only while the server is enabled", async (t) => {
  const state = await mount(t, { servers: [withTools()] });
  t.mock.method(hub, "testMcpServer", async () => ({ id: 1 }));
  t.mock.method(hub, "updateMcpServer", async () => ({}));
  const enabled = t.mock.method(hub, "setMcpServerEnabled", async (_id, on) => {
    state.servers = [withTools({ enabled: on })];
    return {};
  });
  const result = /Test connected in strix: 1 tool listed\./;
  assert.equal(control("Test codegraph").getAttribute("aria-describedby"), null);
  assert.equal(control("Test codegraph").getAttribute("title"), null);

  await click(control("Test codegraph"));
  assert.match(statuses(), result);
  await moreActions("codegraph");
  await click(control("Edit codegraph"));
  await submit();
  assert.doesNotMatch(statuses(), result);

  await click(control("Test codegraph"));
  await click(control("Enabled: codegraph"));
  assert.deepEqual(enabled.mock.calls[0].arguments, [1, false]);
  assert.doesNotMatch(statuses(), result);
  const button = control("Test codegraph");
  assert.equal(button.getAttribute("title"), "Enable the server to test it.");
  assert.equal(document.getElementById(button.getAttribute("aria-describedby")).textContent,
    "Enable the server to test it.");
});

test("a list that cannot be read after a test says so and keeps the rows", async (t) => {
  const state = await mount(t, { servers: [row()] });
  t.mock.method(hub, "testMcpServer", async () => {
    Object.defineProperty(state, "servers", { get() { throw "Hub offline"; } });
    return { id: 1 };
  });

  await click(control("Test codegraph"));

  assert.match(statuses(), /Test connected in strix\. The tool list could not be read again\./);
  assert.match(alerts(), /Could not load MCP servers: Hub offline/);
  assert.equal(all("li.mcp-server").length, 1);
  assert.ok(control("Add server"));
});

test("a locked credential store says how to use the server again", async (t) => {
  await mount(t, { servers: [row({ trust: "credential_store_unavailable" })] });
  assert.match(text(), /Unlock the system credential store to use or change this server\./);
});

test("the project picker names its folder, and the header buttons start closed", async (t) => {
  await mount(t, { servers: [row()] });
  assert.equal(field("Test in").getAttribute("title"), "/work/strix");
  assert.equal(control("Import JSON").getAttribute("aria-expanded"), "false");
  assert.equal(control("Add server").getAttribute("aria-expanded"), "false");
});

test("a failed project list is named, and Test waits for it", async (t) => {
  t.mock.method(hub, "mcpServers", async () => [row()]);
  t.mock.method(hub, "mcpServerProposals", async () => []);
  t.mock.method(hub, "rooms", async () => { throw "Hub offline"; });
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  const mounted = createRoot(root());
  t.after(async () => { await act(async () => mounted.unmount()); client.clear(); });
  await act(async () => mounted.render(createElement(QueryClientProvider, { client }, createElement(McpServers))));

  assert.match(alerts(), /Could not load projects: Hub offline/);
  const button = control("Test codegraph");
  assert.equal(button.disabled, true);
  assert.equal(document.getElementById(button.getAttribute("aria-describedby")).textContent,
    "Test waits for the project list.");
  assert.equal(field("Test in"), undefined);
});
