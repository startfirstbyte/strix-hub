// Pure rules of the MCP servers section. No runtime imports, so `node --test` can load them.
import type {
  McpConnectionState,
  McpPolicy,
  McpProcessStatus,
  McpServer,
  McpServerDraft,
  McpTool,
  McpValidServer,
  RoomInfo,
} from "../../../lib/api";

/** Server and tool names are keys from outside, so `constructor` must not find an inherited value. */
function own<T>(record: Record<string, T>, key: string): T | undefined {
  return Object.hasOwn(record, key) ? record[key] : undefined;
}

export interface ToolRule {
  policy: McpPolicy;
  readOnly: boolean;
  /** The saved Allow or Ask was for an earlier definition of the tool. */
  changed: boolean;
}

/** What the Hub applies to the tool's next call: a changed definition keeps only Block. */
export function toolRule(server: McpValidServer, tool: string): ToolRule {
  const saved = own(server.policies, tool);
  if (!saved) return { policy: "ask", readOnly: false, changed: false };
  if (saved.fingerprint === own(server.tool_fingerprints, tool)) {
    return { policy: saved.policy, readOnly: saved.read_only, changed: false };
  }
  return saved.policy === "block"
    ? { policy: "block", readOnly: false, changed: false }
    : { policy: "ask", readOnly: false, changed: true };
}

/** The listed tools, one per name; `null` when the server has not been asked. */
export function listedTools(server: McpValidServer): McpTool[] | null {
  if (!server.tools) return null;
  const names = new Set<string>();
  return server.tools.filter((tool) => !names.has(tool.name) && Boolean(names.add(tool.name)));
}

/** Query key of the error output of one server's failed processes. */
export const errorOutputKey = (id: number) => ["mcpServerErrorOutput", id];

export const serverName = (server: McpServer) => server.name ?? `Server #${server.id}`;

function connectionLabel(state: McpConnectionState): string {
  switch (state) {
    case "connected":
      return "Connected";
    case "starting":
      return "Starting";
    case "failed":
      return "Failed";
    case "stopped":
      return "Not running";
    default: {
      const unknown: never = state;
      return unknown;
    }
  }
}

/** The one state that stands for all processes. A failed one outranks a connected one, so it is not hidden. */
function liveConnection(statuses: McpProcessStatus[]) {
  return (["failed", "connected", "starting"] as const).find((candidate) =>
    statuses.some((status) => status.state === candidate),
  );
}

function liveState(statuses: McpProcessStatus[]): string {
  const state = liveConnection(statuses);
  // Test stops the process it started, so an idle server must not read as broken.
  return state ? connectionLabel(state) : "On. Starts when an agent uses it.";
}

function liveTone(statuses: McpProcessStatus[]): StatusTone {
  const state = liveConnection(statuses);
  switch (state) {
    case "failed":
      return "err";
    case "connected":
      return "ok";
    case "starting":
      return "warn";
    case undefined:
      return "idle";
    default: {
      const unknown: never = state;
      return unknown;
    }
  }
}

/** Color of the status dot. The text beside it carries the same state. */
export type StatusTone = "ok" | "warn" | "err" | "idle";

export function serverTone(server: McpServer): StatusTone {
  switch (server.trust) {
    case "invalid":
      return "err";
    case "needs_confirmation":
    case "credential_store_unavailable":
      return "warn";
    case "trusted":
      return server.enabled ? liveTone(server.status) : "idle";
    default: {
      const unknown: never = server;
      return unknown;
    }
  }
}

export function serverStateText(server: McpServer): string {
  switch (server.trust) {
    case "invalid":
      return "Invalid";
    case "needs_confirmation":
      return "Needs confirmation";
    case "credential_store_unavailable":
      return "Credential store unavailable";
    case "trusted":
      return server.enabled ? liveState(server.status) : "Off";
    default: {
      const unknown: never = server;
      return unknown;
    }
  }
}

/** The processes worth a line of their own, with where each runs and why it failed. */
export function processLines(
  server: Pick<McpServer, "status">,
): { folder: string; text: string; error: string | null }[] {
  return server.status
    .filter((status) => status.state !== "stopped")
    .map((status) => ({
      folder: status.folder,
      text: `${connectionLabel(status.state)} in ${status.folder}`,
      error: status.last_error,
    }));
}

/** The server when its tool rules are shown: confirmed settings, also while the credential store is locked. */
export function withToolRules(server: McpServer): McpValidServer | null {
  return server.trust === "trusted" || server.trust === "credential_store_unavailable" ? server : null;
}

/** What a collapsed server row says about its tools; `null` while they are unknown. */
export function toolTotals(server: McpValidServer): { total: number; readOnly: number; changed: number } | null {
  const tools = listedTools(server);
  if (!tools) return null;
  const rules = tools.map((tool) => toolRule(server, tool.name));
  return {
    total: tools.length,
    readOnly: rules.filter((rule) => rule.readOnly).length,
    changed: rules.filter((rule) => rule.changed).length,
  };
}

export const toolCountText = (count: number) => `${count} ${count === 1 ? "tool" : "tools"}`;

/** The command on one line, quoting the parts whose boundaries spaces would hide. */
export function commandLine(command: string, args: readonly string[]): string {
  return [command, ...args].map((part) => (/^[^\s"']+$/.test(part) ? part : JSON.stringify(part))).join(" ");
}

export interface EnvRow {
  /** Identifies the row on screen while its name is edited. */
  key: number;
  name: string;
  value: string;
}

export interface McpFormValues {
  name: string;
  command: string;
  argsText: string;
  env: EnvRow[];
  shared: boolean;
}

export function formValues(server?: McpValidServer): McpFormValues {
  return {
    name: server?.name ?? "",
    command: server?.command ?? "",
    argsText: server?.args.join("\n") ?? "",
    env: server?.env_names.map((name, key) => ({ key, name, value: "" })) ?? [],
    shared: server?.shared ?? false,
  };
}

/** One argument per line, sent as typed. */
export const parseArgs = (text: string) => text.split("\n").filter((line) => line !== "");

export interface McpFormErrors {
  name?: string;
  command?: string;
  env?: string;
}

const SERVER_NAME = /^[a-z0-9_-]{1,32}$/;
const ENV_NAME = /^[A-Za-z_][A-Za-z0-9_]*$/;

export function isValidServerName(name: string): boolean {
  return SERVER_NAME.test(name) && name !== "strix";
}

export function isValidEnvName(name: string): boolean {
  return ENV_NAME.test(name) && !name.toUpperCase().startsWith("STRIX_");
}

/** What stops a filled variable row from being sent. `saved` means the Hub already holds a value for the name. */
function envProblem({ name, value }: EnvRow, saved: boolean, repeated: boolean): string | undefined {
  if (!isValidEnvName(name)) return "A variable name uses letters, digits and _, does not start with a digit or STRIX_.";
  if (repeated) return `${name} appears more than once.`;
  if (!value && !saved) return `Enter a value for ${name}.`;
  return undefined;
}

/** The variables the form stands for, with the first problem among them. A saved value left blank is sent as null. */
function envDraft(rows: readonly EnvRow[], savedNames: readonly string[]) {
  const env: [string, string | null][] = [];
  const names = new Set<string>();
  let error: string | undefined;
  for (const row of rows) {
    const { name, value } = row;
    if (!name && !value) continue;
    const saved = savedNames.includes(name);
    error ??= envProblem(row, saved, names.has(name));
    names.add(name);
    env.push([name, value === "" && saved ? null : value]);
  }
  return { env: Object.fromEntries(env), error };
}

/** The request the form stands for, and what stops it from being sent. `server` is the one being edited. */
export function draftFrom(
  form: McpFormValues,
  server?: McpValidServer,
): { draft: McpServerDraft; errors: McpFormErrors } {
  const errors: McpFormErrors = {};
  if (!isValidServerName(form.name)) {
    errors.name = "Use 1 to 32 characters from a-z, 0-9, _ and -. The name strix is taken.";
  }
  // A trimmed path can name another program, and a changed command resets the tool permissions, so an
  // untouched command is sent as saved.
  const command = server && form.command === server.command ? server.command : form.command.trim();
  if (!command.trim()) errors.command = "Enter a command.";

  const { env, error: envError } = envDraft(form.env, server?.env_names ?? []);
  if (envError) errors.env = envError;

  // Lines cannot hold every saved argument (an empty one, or one with a line break), and a changed
  // argument resets the tool permissions, so untouched text sends the saved list.
  const args = server && form.argsText === server.args.join("\n") ? server.args : parseArgs(form.argsText);
  return {
    draft: { name: form.name, command, args, shared: form.shared, env },
    errors,
  };
}

export interface TestProject {
  id: number;
  name: string;
  folder: string;
}

/** Projects a server can be tested in, in the order their rooms are listed: pinned, then recent. */
export function testProjects(rooms: readonly RoomInfo[]): TestProject[] {
  const projects = new Map<number, TestProject>();
  for (const room of rooms) {
    if (room.project_id == null || !room.folder || room.folder_missing || projects.has(room.project_id)) continue;
    projects.set(room.project_id, { id: room.project_id, name: room.project ?? room.folder, folder: room.folder });
  }
  return [...projects.values()];
}

/** The user's choice if it is still listed, else the last viewed room's project, else the first. */
export function selectedProject(
  projects: readonly TestProject[],
  rooms: readonly RoomInfo[],
  chosen: number | null,
  lastRoom: string | null,
): TestProject | null {
  const lastUsed = rooms.find((room) => room.code === lastRoom)?.project_id;
  return (
    projects.find((project) => project.id === chosen) ??
    projects.find((project) => project.id === lastUsed) ??
    projects[0] ??
    null
  );
}
