import { call, enc } from "./client.ts";
import type { Provider } from "./providers.ts";

export type RoomPermissionMode = "auto" | "full_access";

export type PermissionDecision = "once" | "always" | "deny";

/** A proposed rule on the request card (`agy_rule` is the copy to be written for Antigravity). */
export interface PermissionRuleOption {
  rule: string;
  agy_rule: string | null;
}

/** `PermissionRequest.tool_name` of a skill script run. Mirrors the Hub's `SKILL_SCRIPT_TOOL`. */
export const SKILL_SCRIPT_TOOL = "SkillScript";

/** `PermissionRequest.tool_name` of a request to add a script to a skill. Mirrors the Hub's `SKILL_SCRIPT_ADD_TOOL`. */
export const SKILL_SCRIPT_ADD_TOOL = "SkillScriptAdd";

/** `PermissionRequest.tool_name` of a request to change a skill. Mirrors the Hub's `SKILL_EDIT_TOOL`. */
export const SKILL_EDIT_TOOL = "SkillEdit";

/** `PermissionRequest.tool_name` of a call to an MCP server's tool. Mirrors the Hub's `MCP_TOOL`. */
export const MCP_TOOL = "McpTool";

/**
 * `rule` is a Claude-style rule, each line one (the combination rule)
 * `rules` is the same list, one by one.
 */
export interface PermissionRequest {
  id: number;
  member_id: number;
  from: string;
  provider: Provider;
  tool_name: string;
  command: string;
  reason?: string | null;
  rule: string;
  agy_rule: string | null;
  rules: PermissionRuleOption[];
  dangerous: boolean;
  /** Claude is waiting in line: the command without rules is still Allow once. */
  in_turn: boolean;
  /** The rule of thumb is not to separate: only Allow once. */
  once_only: boolean;
  delivery?: "sending" | "failed" | "unconfirmed" | "delivered" | null;
  provider_approval?: boolean;
  /** The waiting skill script card may be always allowed: answer "always" without a rule. */
  script_trust: boolean;
  /** The rules of the waiting card that the project's Always rule covered: that rule doesn't apply. */
  already_allowed: string[];
  status: "pending" | "approved_once" | "approved_always" | "denied" | "expired";
  note: string | null;
  created_at: number;
  decided_at: number | null;
}

export interface PermissionRule {
  id: number;
  project_id: number;
  provider: Provider;
  rule: string;
  scope: "once" | "always";
  member_id: number | null;
  preexisting: boolean;
  created_at: number;
}

export const permissionsApi = {
  setPermissionMode: (
    code: string,
    permissionMode: RoomPermissionMode,
    options?: { confirmFullAccess?: boolean; continueTurn?: boolean },
  ) =>
    call<{ permission_mode: RoomPermissionMode }>("POST", `/rooms/${enc(code)}/permission-mode`, {
      permission_mode: permissionMode,
      ...(options?.confirmFullAccess ? { confirm_full_access: true } : {}),
      ...(options?.continueTurn ? { continue_turn: true } : {}),
    }),
  /** Restarts the write turn that still runs in an earlier mode. `restarted` is false when none does. */
  applyPermissionMode: (code: string) =>
    call<{ restarted: boolean }>("POST", `/rooms/${enc(code)}/permission-mode/apply`),
  clearFullAccess: (code: string) =>
    call<{ permission_mode: RoomPermissionMode | null }>("DELETE", `/rooms/${enc(code)}/permission-mode`),
  permissions: (code: string) => call<PermissionRequest[]>("GET", `/rooms/${enc(code)}/permissions`),
  /** `rule`: rules selected, one line per line; empty = use the proposed rule. */
  decidePermission: (id: number, decision: PermissionDecision, rule?: string, note?: string) =>
    call("POST", `/permissions/${id}`, { decision, rule, note }),
  permissionRules: (projectId: number) => call<PermissionRule[]>("GET", `/projects/${projectId}/permission-rules`),
  revokePermissionRule: (id: number) => call("DELETE", `/permission-rules/${id}`),
};
