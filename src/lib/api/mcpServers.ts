import { call } from "./client.ts";

/** The user's rule for one tool. Mirrors the Rust `Policy` enum. */
export type McpPolicy = "allow" | "ask" | "block";

/** Whether a stored server can be used. `invalid` rows cannot be read, the rest mirror the Rust `Trust` enum. */
export type McpTrust = "trusted" | "needs_confirmation" | "credential_store_unavailable" | "invalid";

/** State of one server process. Mirrors the Rust `Status` enum. */
export type McpConnectionState = "connected" | "starting" | "stopped" | "failed";

export interface McpToolPolicy {
  policy: McpPolicy;
  read_only: boolean;
  /** Definition the user chose for. A tool with another fingerprint has changed since. */
  fingerprint: string;
}

/** The parts of an MCP tool definition that Connections shows. All of it is text from the server. */
export interface McpTool {
  name: string;
  description?: string | null;
  annotations?: { readOnlyHint?: unknown } | null;
}

/** One process of a server; a server has one per project folder, or one in all when shared. */
export interface McpProcessStatus {
  folder: string;
  state: McpConnectionState;
  last_error: string | null;
}

/** What a failed process wrote to stderr; `null` when it wrote nothing. Text from the server. */
export interface McpErrorOutput {
  folder: string;
  output: string | null;
}

export interface McpInvalidServer {
  id: number;
  /** `null` when the stored name itself cannot be read. */
  name: string | null;
  trust: "invalid";
  status: McpProcessStatus[];
}

export interface McpValidServer {
  id: number;
  name: string;
  trust: Exclude<McpTrust, "invalid">;
  command: string;
  args: string[];
  /** Names only: the Hub never returns a saved value. */
  env_names: string[];
  shared: boolean;
  enabled: boolean;
  revision: number;
  policies: Record<string, McpToolPolicy>;
  /** The last list the server returned; `null` until it has been asked. */
  tools: McpTool[] | null;
  /** Fingerprint of each listed tool's current definition. */
  tool_fingerprints: Record<string, string>;
  /** Stands for the settings and policies shown here when the user confirms them. */
  digest: string;
  status: McpProcessStatus[];
}

export type McpServer = McpValidServer | McpInvalidServer;

export interface McpServerDraft {
  name: string;
  command: string;
  args: string[];
  shared: boolean;
  /** `null` keeps the saved value of an existing name. */
  env: Record<string, string | null>;
}

/** A server an agent asks the user to add. It names environment variables and holds no value. */
export interface McpServerProposal {
  id: number;
  name: string;
  command: string;
  args: string[];
  env_names: string[];
  shared: boolean;
  /** Why the agent suggests it, on one line. */
  reason: string;
  /** Label of the member that proposed it. */
  proposed_by: string;
  created_at: number;
}

export interface McpPolicyChoice {
  revision: number;
  tool: string;
  fingerprint: string;
  policy: McpPolicy;
  read_only: boolean;
}

// The responses of changes carry no trust, digest or status, so callers read the list again.
export const mcpServersApi = {
  mcpServers: () => call<McpServer[]>("GET", "/mcp-servers"),
  createMcpServer: (draft: McpServerDraft) => call<unknown>("POST", "/mcp-servers", draft),
  mcpServerProposals: () => call<McpServerProposal[]>("GET", "/mcp-server-proposals"),
  dismissMcpServerProposal: (id: number) => call<unknown>("DELETE", `/mcp-server-proposals/${id}`),
  updateMcpServer: (id: number, draft: McpServerDraft) => call<unknown>("POST", `/mcp-servers/${id}`, draft),
  deleteMcpServer: (id: number) => call<unknown>("DELETE", `/mcp-servers/${id}`),
  setMcpServerEnabled: (id: number, enabled: boolean) =>
    call<unknown>("POST", `/mcp-servers/${id}/enabled`, { enabled }),
  confirmMcpServer: (id: number, digest: string) => call<unknown>("POST", `/mcp-servers/${id}/confirm`, { digest }),
  setMcpToolPolicy: (id: number, choice: McpPolicyChoice) =>
    call<unknown>("POST", `/mcp-servers/${id}/policy`, choice),
  /** Start the server in the project's folder, list its tools and stop it. */
  testMcpServer: (id: number, project: number) =>
    call<{ id: number }>("POST", `/mcp-servers/${id}/test`, { project }),
  /** A POST, because the desktop sends its owner key only with changes. */
  mcpServerErrorOutput: (id: number) => call<McpErrorOutput[]>("POST", `/mcp-servers/${id}/error-output`, {}),
};
