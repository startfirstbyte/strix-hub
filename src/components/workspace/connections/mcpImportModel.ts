import type { McpServer, McpServerDraft } from "../../../lib/api";
import { isValidEnvName, isValidServerName } from "./mcpServerModel.ts";

type Entry = {
  source: string;
  ignored: string[];
} & ({ reason: string } | { draft: McpServerDraft });

export type Choice = { selected: boolean; name: string; replaceDigest?: string };

function record(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

const supported = new Set(["command", "args", "env", "type"]);

function entry(source: string, value: unknown): Entry {
  if (!record(value)) return { source, ignored: [], reason: "Expected a server object." };
  const ignored = Object.keys(value).filter((key) => !supported.has(key));
  const skip = (reason: string) => ({ source, ignored, reason });
  if (["url", "serverUrl", "httpUrl"].some((key) => Object.hasOwn(value, key)) ||
      (Object.hasOwn(value, "type") && value.type !== "stdio")) {
    return skip("Remote/URL servers are not supported yet.");
  }
  const { command, args = [], env = {} } = value;
  if (typeof command !== "string" || !command.trim()) return skip("Missing or invalid command.");
  if (!Array.isArray(args) || !args.every((arg) => typeof arg === "string")) {
    return skip("Expected an array of strings for args.");
  }
  if (!record(env)) return skip("Expected an object for env.");
  const variables: [string, string][] = [];
  for (const [key, secret] of Object.entries(env)) {
    if (!isValidEnvName(key) || typeof secret !== "string") {
      return skip("Invalid environment name or non-string value. STRIX_ names are reserved.");
    }
    variables.push([key, secret]);
  }
  return { source, ignored, draft: { name: source, command, args, env: Object.fromEntries(variables), shared: false } };
}

export function parseImport(text: string): Entry[] {
  let parsed: unknown;
  try {
    parsed = JSON.parse(text);
  } catch {
    throw new Error("Invalid JSON. Check the quotes, commas and braces.");
  }
  if (!record(parsed) || !record(parsed.mcpServers)) throw new Error("Expected an mcpServers object.");
  const entries = Object.entries(parsed.mcpServers);
  if (!entries.length) throw new Error("No servers in mcpServers.");
  return entries.map(([name, value]) => entry(name, value));
}

export function initialChoice(source: string, servers: McpServer[]): Choice {
  return { name: source, selected: !servers.some((server) => server.name === source) };
}

/** What stops an entry from being imported under `name`; empty when nothing does. */
function nameProblem(name: string, { existing, replace, replaceDigest, duplicate }: {
  existing: McpServer | undefined;
  replace: number | undefined;
  replaceDigest: string | undefined;
  duplicate: boolean;
}): string {
  if (!isValidServerName(name)) return "Rename using 1–32 lowercase letters, digits, _ or -. The name strix is reserved.";
  if (existing && replace === undefined) return "Name in use. Skip or rename this entry.";
  if (replaceDigest !== undefined && !existing) return "Server removed. Review the name again.";
  return duplicate ? "Duplicate name in the selection." : "";
}

export function planImport(entries: Entry[], choices: Choice[], servers: McpServer[]) {
  return entries.map((item, index) => {
    const { name, selected, replaceDigest } = choices[index];
    const existing = servers.find((server) => server.name === name);
    const target = existing?.trust === "trusted" ? existing : undefined;
    const replace = target && target.digest === replaceDigest ? target.id : undefined;
    const duplicate = choices.some((other, i) => i !== index && other.selected && other.name === name && "draft" in entries[i]);
    const error = nameProblem(name, { existing, replace, replaceDigest, duplicate });
    const draft = selected && !error && "draft" in item
      ? { ...item.draft, name, shared: target?.shared ?? false }
      : undefined;
    return { item, choice: choices[index], error, target, replace, draft };
  });
}
