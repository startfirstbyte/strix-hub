import { call, enc } from "./client.ts";
import type { Provider } from "./providers.ts";

export type RoomPermissionMode = "auto" | "manual" | "accept_edits" | "full_access";

export type PermissionModeMessages = Partial<Record<RoomPermissionMode, string[]>>;

/** `always_role`: always permitted, but only with the agent holding the role of the requesting agent (only Claude). */
export type PermissionDecision = "once" | "always" | "always_role" | "deny";

/** A proposed rule on the request card (`agy_rule` is the copy to be written for Antigravity). */
export interface PermissionRuleOption {
  rule: string;
  agy_rule: string | null;
}

/** `PermissionRequest.tool_name` of a skill script run. Mirrors the Hub's `SKILL_SCRIPT_TOOL`. */
export const SKILL_SCRIPT_TOOL = "SkillScript";

/**
 * `rule` is a Claude-style rule, each line one (the combination rule)
 * `rules` is the same list, one by one.
 */
export interface PermissionRequest {
  id: number;
  member_id: number;
  from: string;
  role: string | null;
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
  /** The rule points to one role; null = every agent of the project. */
  role_id: number | null;
  role: string | null;
  preexisting: boolean;
  created_at: number;
}

export const permissionsApi = {
  setPermissionMode: (
    code: string,
    permissionMode: RoomPermissionMode,
    options?: { confirmFullAccess?: boolean },
  ) =>
    call<{ permission_mode: RoomPermissionMode }>("POST", `/rooms/${enc(code)}/permission-mode`, {
      permission_mode: permissionMode,
      ...(options?.confirmFullAccess ? { confirm_full_access: true } : {}),
    }),
  clearFullAccess: (code: string) =>
    call<{ permission_mode: RoomPermissionMode | null }>("DELETE", `/rooms/${enc(code)}/permission-mode`),
  permissions: (code: string) => call<PermissionRequest[]>("GET", `/rooms/${enc(code)}/permissions`),
  /** `rule`: rules selected, one line per line; empty = use the proposed rule. */
  decidePermission: (id: number, decision: PermissionDecision, rule?: string, note?: string) =>
    call("POST", `/permissions/${id}`, { decision, rule, note }),
  permissionRules: (projectId: number) => call<PermissionRule[]>("GET", `/projects/${projectId}/permission-rules`),
  revokePermissionRule: (id: number) => call("DELETE", `/permission-rules/${id}`),
};
